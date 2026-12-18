//! Shared published-generation cache (only used by the opt-in local runtime).
use super::{snapshot::read_snapshot, RelateStore};
use anyhow::{ensure, Context, Result};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::SystemTime,
};

#[derive(Default)]
pub struct SnapshotCache {
    state: Mutex<State>,
    staging: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct State {
    generation: Option<Generation>,
    writers: usize,
}

#[derive(PartialEq, Eq)]
struct Identity {
    path: PathBuf,
    dev: u64,
    inode: u64,
    len: u64,
    modified: SystemTime,
}

impl Identity {
    fn read(path: &Path) -> Result<Self> {
        let meta = fs::symlink_metadata(path).with_context(|| {
            format!(
                "read code index {}; run chaos migrate if missing",
                path.display()
            )
        })?;
        ensure!(
            meta.is_file(),
            "expected a regular file at {}",
            path.display()
        );
        Ok(Self {
            path: path.into(),
            dev: meta.dev(),
            inode: meta.ino(),
            len: meta.len(),
            modified: meta.modified()?,
        })
    }
}

struct Generation {
    identity: Identity,
    active: Weak<RelateStore>,
    idle: Option<Arc<RelateStore>>,
}

pub struct WriteScope<'a>(&'a SnapshotCache);

impl Drop for WriteScope<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.state.lock() {
            state.writers -= 1;
        }
    }
}

impl SnapshotCache {
    pub fn open(&self, path: &Path) -> Result<Arc<RelateStore>> {
        // Coalesce cold opens of large snapshots. Re-stat on both sides of the
        // library open, because publication may race the path lookup.
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("snapshot cache lock poisoned"))?;
        loop {
            let identity = Identity::read(path)?;
            let keep_idle = state.writers == 0;
            if let Some(entry) = &mut state.generation {
                if entry.identity == identity {
                    if let Some(active) = entry.active.upgrade() {
                        if keep_idle && entry.idle.is_none() {
                            entry.idle = Some(active.clone());
                        }
                        return Ok(active);
                    }
                }
            }
            // Existing callers own their generation until their tool finishes.
            state.generation = None;
            let opened = read_snapshot(path);
            if Identity::read(path)? != identity {
                continue;
            }
            let store = Arc::new(opened?);
            tracing::debug!(path = %path.display(), "opened shared code snapshot");
            state.generation = Some(Generation {
                identity,
                active: Arc::downgrade(&store),
                idle: keep_idle.then(|| store.clone()),
            });
            return Ok(store);
        }
    }

    /// Serialize in-process writers asynchronously before they acquire the
    /// on-disk staging lock, leaving runtime workers available to the writer.
    pub async fn serialize_writes(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.staging.lock().await
    }

    /// Release the idle database while a write stages its separate copy.
    /// Readers can still share a generation they already hold.
    pub fn before_write(&self) -> Result<WriteScope<'_>> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("snapshot cache lock poisoned"))?;
        state.writers += 1;
        if let Some(entry) = &mut state.generation {
            entry.idle = None;
        }
        Ok(WriteScope(self))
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
