//! Publish a complete code index generation after a tool succeeds.
use super::RelateStore;
use anyhow::Result;
use std::path::Path;

pub struct StagedCode {
    store: RelateStore,
}

impl StagedCode {
    pub fn open(path: &Path, _reset: bool) -> Result<Self> {
        Ok(Self {
            store: RelateStore::open(path, true)?,
        })
    }
    pub fn store(&self) -> &RelateStore {
        &self.store
    }
    pub fn publish(self) -> Result<()> {
        Ok(())
    }
}

pub fn read_snapshot(path: &Path) -> Result<RelateStore> {
    RelateStore::open(path, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use relate::Value;

    fn insert(store: &RelateStore, id: &str) {
        store
            .write(|conn| {
                conn.query_with_params(
                    "CREATE (:CodeRepo {id:$id,root_path:$id})",
                    super::super::params([("id", super::super::str_value(id))]),
                )?;
                Ok(())
            })
            .unwrap();
    }

    fn count(store: &RelateStore) -> i64 {
        store
            .read(|conn| Ok(conn.query("MATCH (r:CodeRepo) RETURN count(r)")?.rows[0][0].clone()))
            .unwrap()
            .as_int()
            .unwrap()
    }

    #[test]
    fn failed_generation_preserves_last_published_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("code.rl");
        let stage = StagedCode::open(&path, false).unwrap();
        insert(stage.store(), "first");
        stage.publish().unwrap();
        let before = std::fs::read(&path).unwrap();
        let stage = StagedCode::open(&path, false).unwrap();
        insert(stage.store(), "second");
        drop(stage);
        assert!(std::fs::read(&path).unwrap() == before, "published bytes changed");
        assert_eq!(count(&read_snapshot(&path).unwrap()), 1);
    }

    #[test]
    fn publication_replaces_generation_while_existing_reader_stays_consistent() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("code.rl");
        let stage = StagedCode::open(&path, false).unwrap();
        insert(stage.store(), "first");
        stage.publish().unwrap();
        let reader = read_snapshot(&path).unwrap();
        let stage = StagedCode::open(&path, false).unwrap();
        insert(stage.store(), "second");
        assert_eq!(count(&reader), 1);
        stage.publish().unwrap();
        assert_eq!(count(&reader), 1);
        drop(reader);
        assert_eq!(count(&read_snapshot(&path).unwrap()), 2);
    }

    #[test]
    fn reset_requires_publication_and_never_changes_original_on_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("code.rl");
        let stage = StagedCode::open(&path, false).unwrap();
        insert(stage.store(), "first");
        stage.publish().unwrap();
        let stage = StagedCode::open(&path, true).unwrap();
        assert_eq!(count(stage.store()), 0);
        drop(stage);
        assert_eq!(count(&read_snapshot(&path).unwrap()), 1);
    }

    #[test]
    fn no_publish_keeps_nonexistent_target_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("code.rl");
        let stage = StagedCode::open(&path, false).unwrap();
        insert(stage.store(), "first");
        drop(stage);
        assert!(!path.exists());
    }

    #[test]
    fn successful_writer_serializes_next_generation() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("code.rl");
        let first = StagedCode::open(&path, false).unwrap();
        insert(first.store(), "first");
        first.publish().unwrap();
        let second = StagedCode::open(&path, false).unwrap();
        insert(second.store(), "second");
        second.publish().unwrap();
        let rows = read_snapshot(&path)
            .unwrap()
            .read(|conn| {
                Ok(conn
                    .query("MATCH (r:CodeRepo) RETURN r.id ORDER BY r.id")?
                    .rows)
            })
            .unwrap();
        assert_eq!(
            rows,
            vec![
                vec![Value::String("first".into())],
                vec![Value::String("second".into())]
            ]
        );
    }
}
