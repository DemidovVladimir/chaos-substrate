//! Shared published-generation cache (only used by the opt-in local runtime).
use super::{snapshot::read_snapshot, RelateStore};
use anyhow::Result;
use std::{marker::PhantomData, path::Path, sync::Arc};

#[derive(Default)]
pub struct SnapshotCache;
pub struct WriteScope<'a>(PhantomData<&'a SnapshotCache>);
impl SnapshotCache {
    pub fn open(&self, path: &Path) -> Result<Arc<RelateStore>> {
        Ok(Arc::new(read_snapshot(path)?))
    }
    pub fn before_write(&self) -> Result<WriteScope<'_>> {
        Ok(WriteScope(PhantomData))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::relate_store::snapshot::StagedCode;
    fn publish(path: &Path, id: &str) {
        let stage = StagedCode::open(path, false).unwrap();
        stage
            .store()
            .write(|c| {
                c.query_with_params(
                    "CREATE (:CodeRepo {id:$id,root_path:$id})",
                    super::super::params([("id", super::super::str_value(id))]),
                )?;
                Ok(())
            })
            .unwrap();
        stage.publish().unwrap();
    }
    fn count(store: &RelateStore) -> i64 {
        store
            .read(|c| {
                Ok(c.query("MATCH (r:CodeRepo) RETURN count(r)")?.rows[0][0]
                    .as_int()
                    .unwrap())
            })
            .unwrap()
    }
    #[test]
    fn callers_share_one_generation_and_rename_refreshes_without_invalidating_reader() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("code.rl");
        publish(&path, "first");
        let cache = SnapshotCache::default();
        let first = cache.open(&path).unwrap();
        let second = cache.open(&path).unwrap();
        assert!(
            Arc::ptr_eq(&first, &second),
            "published generation reopened for a second reader"
        );
        publish(&path, "second");
        let new = cache.open(&path).unwrap();
        assert!(!Arc::ptr_eq(&first, &new));
        assert_eq!(count(&first), 1);
        assert_eq!(count(&new), 2);
        assert!(Arc::ptr_eq(&new, &cache.open(&path).unwrap()));
    }
    #[test]
    fn writes_release_idle_snapshot_and_active_reads_only_pin_weak_generation() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("code.rl");
        publish(&path, "first");
        let cache = SnapshotCache::default();
        let first = cache.open(&path).unwrap();
        let weak = Arc::downgrade(&first);
        drop(first);
        assert!(
            weak.upgrade().is_some(),
            "idle read snapshot was not cached"
        );
        let writing = cache.before_write().unwrap();
        assert!(
            weak.upgrade().is_none(),
            "idle snapshot retained during staging"
        );
        let active = cache.open(&path).unwrap();
        let weak = Arc::downgrade(&active);
        assert!(Arc::ptr_eq(&active, &cache.open(&path).unwrap()));
        let second_writer = cache.before_write().unwrap();
        drop(writing);
        drop(active);
        assert!(
            weak.upgrade().is_none(),
            "overlapping writer retained idle snapshot"
        );
        drop(second_writer);
        let after = cache.open(&path).unwrap();
        let weak = Arc::downgrade(&after);
        drop(after);
        assert!(weak.upgrade().is_some());
    }
}
