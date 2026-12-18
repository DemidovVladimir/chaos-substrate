//! Embedded graph storage for the code index.

use anyhow::{ensure, Context, Result};
use relate::{Connection, Database, OpenMode, OpenOptions};
use std::path::Path;
use std::time::Duration;

pub struct RelateStore {
    db: Database,
    writable: bool,
}

impl RelateStore {
    pub fn open(path: &Path, writable: bool) -> Result<Self> {
        let path = path.to_str().context("Relate path must be UTF-8")?;
        let db = if writable {
            Database::open_with(
                path,
                OpenOptions {
                    checkpoint_interval: Some(Duration::ZERO),
                    ..OpenOptions::with_mode(OpenMode::Writable)
                },
            )?
        } else {
            Database::open_read_only(path)?
        };
        Ok(Self { db, writable })
    }

    pub fn read<T>(&self, query: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        query(&mut self.db.connect()?)
    }

    pub fn write<T>(&self, change: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        ensure!(self.writable, "code store is read-only");
        change(&mut self.db.connect()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use relate::Value;

    #[test]
    fn failed_graph_write_leaves_no_partial_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("code.rl");
        let store = RelateStore::open(&path, true).unwrap();
        let result: Result<()> = store.write(|conn| {
            conn.query("CREATE (:CodeRepo {id:'first', root_path:'/test/first'})")?;
            bail!("injected failure after first mutation");
        });
        assert!(result.unwrap_err().to_string().contains("injected failure"));
        drop(store);
        let reader = RelateStore::open(&path, false).unwrap();
        assert_eq!(
            reader
                .read(|c| Ok(c.query("MATCH (r:CodeRepo) RETURN count(r)")?.rows))
                .unwrap(),
            vec![vec![Value::Int(0)]],
            "failed transaction must not publish a partial graph"
        );
    }

    #[test]
    fn code_schema_rejects_duplicate_repository_identity() {
        let dir = tempfile::tempdir().unwrap();
        let store = RelateStore::open(&dir.path().join("code.rl"), true).unwrap();
        store
            .write(|c| {
                c.query("CREATE (:CodeRepo {id:'r', root_path:'/repo'})")?;
                Ok(())
            })
            .unwrap();
        assert!(store
            .write(|c| {
                c.query("CREATE (:CodeRepo {id:'r', root_path:'/other'})")?;
                Ok(())
            })
            .is_err());
    }
}
