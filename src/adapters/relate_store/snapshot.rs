//! Publish a complete code index generation after a tool succeeds.
use super::RelateStore;
use anyhow::{ensure, Context, Result};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

/// An unpublished database copy. A separate advisory lock serializes writers,
/// while readers open the last published file. Pending data is recovered by
/// the next writer if the process is killed before Drop runs.
pub struct StagedCode {
    store: RelateStore,
    pending: PendingFile,
    target: PathBuf,
    _lock: File,
}

struct PendingFile(PathBuf);

impl Drop for PendingFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn adjacent(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .expect("validated database file name")
        .to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

fn regular_file(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.is_file(),
                "expected a regular file at {}",
                path.display()
            );
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

#[cfg(unix)]
fn private_permissions(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(not(unix))]
fn private_permissions(_: &Path) -> Result<()> {
    Ok(())
}

impl StagedCode {
    pub fn open(path: &Path, reset: bool) -> Result<Self> {
        let name = path.file_name().context("database path must name a file")?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let target = parent.canonicalize()?.join(name);
        let lock_path = adjacent(&target, ".chaos-writer.lock");
        regular_file(&lock_path)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        private_permissions(&lock_path)?;
        lock.lock().context("lock code index writer")?;
        let exists = regular_file(&target)?;
        let pending_path = adjacent(&target, ".chaos-pending.rl");
        if regular_file(&pending_path)? {
            fs::remove_file(&pending_path)?;
        }
        let pending = PendingFile(pending_path);
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&pending.0)?;
        private_permissions(&pending.0)?;
        if exists && !reset {
            fs::copy(&target, &pending.0)?;
            private_permissions(&pending.0)?;
        }
        let store = RelateStore::open(&pending.0, true)?;
        Ok(Self {
            store,
            pending,
            target,
            _lock: lock,
        })
    }

    pub fn store(&self) -> &RelateStore {
        &self.store
    }

    pub fn publish(self) -> Result<()> {
        let Self {
            store,
            pending,
            target,
            _lock,
        } = self;
        let result = (|| {
            store.db.checkpoint_if_pending()?;
            drop(store);
            File::open(&pending.0)?.sync_all()?;
            fs::rename(&pending.0, &target).context("publish code index generation")?;
            #[cfg(unix)]
            File::open(target.parent().context("database parent")?)?.sync_all()?;
            Ok(())
        })();
        drop(pending);
        drop(_lock);
        result
    }
}

pub fn read_snapshot(path: &Path) -> Result<RelateStore> {
    ensure!(
        regular_file(path)?,
        "code index {} does not exist; run chaos migrate",
        path.display()
    );
    // An atomic replacement can race the library opening and checking the
    // inode. A retry opens the new published generation.
    let before = fs::metadata(path)?.modified()?;
    match RelateStore::open(path, false) {
        Err(_) if fs::metadata(path)?.modified()? != before => RelateStore::open(path, false),
        result => result,
    }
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
        assert!(
            std::fs::read(&path).unwrap() == before,
            "published bytes changed"
        );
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
    fn killed_writer_child() {
        let Some(path) = std::env::var_os("CHAOS_TEST_KILL_WRITER_PATH") else {
            return;
        };
        let path = PathBuf::from(path);
        let stage = StagedCode::open(&path, false).unwrap();
        insert(stage.store(), "unpublished");
        fs::write(path.with_extension("ready"), b"ready").unwrap();
        loop {
            std::thread::park();
        }
    }

    #[test]
    fn killed_writer_preserves_snapshot_and_next_writer_recovers() {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("code.rl");
        let stage = StagedCode::open(&path, false).unwrap();
        insert(stage.store(), "first");
        stage.publish().unwrap();
        let before = fs::read(&path).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "adapters::relate_store::snapshot::tests::killed_writer_child",
            ])
            .env("CHAOS_TEST_KILL_WRITER_PATH", &path)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let started = Instant::now();
        while !path.with_extension("ready").exists() && started.elapsed() < Duration::from_secs(10)
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(
            path.with_extension("ready").exists(),
            "child did not stage mutation"
        );
        assert!(
            fs::read(&path).unwrap() == before,
            "published bytes changed after kill"
        );
        assert_eq!(count(&read_snapshot(&path).unwrap()), 1);
        let stage = StagedCode::open(&path, false).unwrap();
        insert(stage.store(), "second");
        stage.publish().unwrap();
        assert_eq!(count(&read_snapshot(&path).unwrap()), 2);
    }

    #[test]
    fn competing_writer_stages_latest_published_generation() {
        use std::sync::mpsc;
        use std::time::Duration;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("code.rl");
        let first = StagedCode::open(&path, false).unwrap();
        insert(first.store(), "first");
        let (tx, rx) = mpsc::channel();
        let next_path = path.clone();
        let next = std::thread::spawn(move || {
            let second = StagedCode::open(&next_path, false).unwrap();
            tx.send(count(second.store())).unwrap();
            insert(second.store(), "second");
            second.publish().unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        first.publish().unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), 1);
        next.join().unwrap();
        assert_eq!(count(&read_snapshot(&path).unwrap()), 2);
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
