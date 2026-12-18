//! Publish a complete code index generation after a tool succeeds.
use super::RelateStore;
use anyhow::{ensure, Context, Result};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const MIB: u64 = 1024 * 1024;
#[derive(Clone, Copy)]
struct CompactionPolicy {
    initial_bytes: u64,
    min_growth_bytes: u64,
}
const DEFAULT_COMPACTION: CompactionPolicy = CompactionPolicy {
    initial_bytes: 32 * MIB,
    min_growth_bytes: 16 * MIB,
};
impl CompactionPolicy {
    fn should_compact(self, size: u64, baseline: Option<u64>) -> bool {
        baseline.map_or(size >= self.initial_bytes, |baseline| {
            // A tiny update after a native clone uses about twice the live
            // snapshot bytes before the freed pages are reused. Allow that
            // headroom and compact only at 2.5 times the baseline or more.
            let growth = size.saturating_sub(baseline);
            growth >= self.min_growth_bytes
                && growth >= baseline.saturating_add(baseline.div_ceil(2))
        })
    }
}

/// An unpublished database copy. A separate advisory lock serializes writers,
/// while readers open the last published file. Pending data is recovered by
/// the next writer if the process is killed before Drop runs.
pub struct StagedCode {
    store: RelateStore,
    pending: PendingFile,
    target: PathBuf,
    baseline: Option<u64>,
    lock: File,
}

struct PendingFile(PathBuf);

impl Drop for PendingFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// The existing lock file holds only a best-effort physical-size heuristic.
/// A changed/restored database or a partial record simply loses the baseline.
const BASELINE_MAGIC: &[u8; 8] = b"CHCMP001";

fn read_baseline(lock: &mut File, published: Option<u64>) -> Option<u64> {
    let mut record = [0u8; 24];
    let published = published?;
    if lock.metadata().ok()?.len() != record.len() as u64 {
        return None;
    }
    lock.seek(SeekFrom::Start(0)).ok()?;
    lock.read_exact(&mut record).ok()?;
    if &record[..8] != BASELINE_MAGIC {
        return None;
    }
    let recorded_size = u64::from_le_bytes(record[8..16].try_into().ok()?);
    let baseline = u64::from_le_bytes(record[16..24].try_into().ok()?);
    (recorded_size == published && baseline > 0 && baseline <= published).then_some(baseline)
}

fn remember_baseline(lock: &mut File, published: u64, baseline: u64) {
    let result = (|| -> std::io::Result<()> {
        lock.seek(SeekFrom::Start(0))?;
        let mut record = [0u8; 24];
        record[..8].copy_from_slice(BASELINE_MAGIC);
        record[8..16].copy_from_slice(&published.to_le_bytes());
        record[16..24].copy_from_slice(&baseline.to_le_bytes());
        lock.write_all(&record)?;
        lock.set_len(record.len() as u64)
    })();
    // Publication has already succeeded. A heuristic write must never turn
    // acknowledged graph publication into a failed index operation.
    if let Err(error) = result {
        tracing::warn!(%error,"could not record code snapshot compaction baseline");
    }
}

/// Relate's native clone requires a nonexistent path. Keep the intermediate
/// graph in a private directory so its bytes are private from creation.
struct CompactDirectory(PathBuf);
impl CompactDirectory {
    fn create(path: PathBuf) -> Result<Self> {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&path)
            .context("create private compact staging directory")?;
        Ok(Self(path))
    }
    fn file(&self) -> PathBuf {
        self.0.join("code.rl")
    }
}
impl Drop for CompactDirectory {
    fn drop(&mut self) {
        let _ = cleanup_compact(&self.0);
    }
}
fn cleanup_compact(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => ensure!(
            meta.is_dir(),
            "expected a code compact staging directory at {}",
            path.display()
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    let file = path.join("code.rl");
    if regular_file(&file)? {
        fs::remove_file(file)?;
    }
    // Refuse to delete unexpected contents instead of recursive removal.
    fs::remove_dir(path).context("remove abandoned code compact staging directory")?;
    Ok(())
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
        let mut lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        private_permissions(&lock_path)?;
        lock.lock().context("lock code index writer")?;
        let exists = regular_file(&target)?;
        let published_size = if exists && !reset {
            Some(target.metadata()?.len())
        } else {
            None
        };
        let baseline = read_baseline(&mut lock, published_size);
        cleanup_compact(&adjacent(&target, ".chaos-compact"))?;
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
            baseline,
            lock,
        })
    }

    pub fn store(&self) -> &RelateStore {
        &self.store
    }

    pub fn publish(self) -> Result<()> {
        self.publish_with_policy(DEFAULT_COMPACTION)
    }

    fn publish_with_policy(self, policy: CompactionPolicy) -> Result<()> {
        // A writer may discover after acquiring the lock that another writer
        // already completed the delta. Do not evict readers of that generation
        // or compact/copy a graph that had no successful writes.
        if !self.store.has_committed_changes() {
            tracing::debug!(path = %self.target.display(), "skipped publishing untouched code snapshot");
            return Ok(());
        }
        let Self {
            store,
            pending,
            target,
            baseline,
            mut lock,
        } = self;
        let result = (|| {
            store.db.checkpoint_if_pending()?;
            drop(store);
            let pending_size = pending.0.metadata()?.len();
            let mut next_baseline = baseline.unwrap_or(pending_size).min(pending_size);
            let compact = if policy.should_compact(pending_size, baseline) {
                let directory = CompactDirectory::create(adjacent(&target, ".chaos-compact"))?;
                let candidate = directory.file();
                relate::Database::clone(
                    pending
                        .0
                        .to_str()
                        .context("pending code path must be UTF-8")?,
                    candidate
                        .to_str()
                        .context("compact code path must be UTF-8")?,
                    relate::CloneOptions::default(),
                )
                .context("compact code index generation")?;
                private_permissions(&candidate)?;
                // Clone validates the source; reopen the destination before
                // any rename so a corrupt/unsupported clone cannot publish.
                drop(
                    RelateStore::open(&candidate, false)
                        .context("verify compact code index generation")?,
                );
                let candidate_bytes = candidate.metadata()?.len();
                next_baseline = candidate_bytes.min(pending_size);
                if candidate_bytes < pending_size {
                    Some(directory)
                } else {
                    None
                }
            } else {
                None
            };
            let selected = compact
                .as_ref()
                .map_or_else(|| pending.0.clone(), CompactDirectory::file);
            let published_bytes = selected.metadata()?.len();
            File::open(&selected)?.sync_all()?;
            fs::rename(&selected, &target).context("publish code index generation")?;
            #[cfg(unix)]
            File::open(target.parent().context("database parent")?)?.sync_all()?;
            remember_baseline(&mut lock, published_bytes, next_baseline);
            Ok(())
        })();
        drop(pending);
        drop(lock);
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

    const FORCE_COMPACTION: CompactionPolicy = CompactionPolicy {
        initial_bytes: 0,
        min_growth_bytes: 0,
    };

    #[test]
    fn compaction_growth_thresholds_are_based_on_baseline() {
        assert!(!DEFAULT_COMPACTION.should_compact(32 * MIB - 1, None));
        assert!(DEFAULT_COMPACTION.should_compact(32 * MIB, None));
        // A tiny stamp change after native compaction physically needs
        // about a second live snapshot. Do not compact on that headroom.
        assert!(!DEFAULT_COMPACTION.should_compact(40 * MIB, Some(20 * MIB)));
        assert!(!DEFAULT_COMPACTION.should_compact(49 * MIB, Some(20 * MIB)));
        assert!(DEFAULT_COMPACTION.should_compact(50 * MIB, Some(20 * MIB)));
        assert!(!DEFAULT_COMPACTION.should_compact(200 * MIB, Some(100 * MIB)));
        assert!(DEFAULT_COMPACTION.should_compact(250 * MIB, Some(100 * MIB)));
        assert!(!DEFAULT_COMPACTION.should_compact(18 * MIB, Some(5 * MIB)));
        assert!(DEFAULT_COMPACTION.should_compact(21 * MIB, Some(5 * MIB)));
        assert!(!DEFAULT_COMPACTION.should_compact(10 * MIB, Some(20 * MIB)));
    }

    #[test]
    fn compacted_publication_preserves_actual_graph_and_native_vectors() {
        use super::super::{params, str_value, vector_value, VectorKind};
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("code.rl");
        let stage = StagedCode::open(&path, false).unwrap();
        let store = stage.store();
        insert(store, "first");
        store.ensure_vector_index(VectorKind::Chunk, 3).unwrap();
        store.write(|c| {c.query_with_params("CREATE (c:CodeChunk {id:'chunk',header:'source α',body:'exact code'})-[:HAS_EMBEDDING]->(:CodeEmbedding:CodeEmbeddingD3 {key:'vector',repo_id:'first',model_key:'m',file_id:'f',embedding:vector($v,3,FLOAT32)})",params([("v",vector_value(&[0.125,-0.5,0.75])?)]))?;Ok(())}).unwrap();
        // Repeated snapshots create obsolete bundle pages even though the
        // logical graph stays small. The compacted copy must retain the final
        // value and the exact vector/index.
        for iteration in 0..12 {
            store
                .write(|c| {
                    c.query_with_params(
                        "MATCH (r:CodeRepo {id:'first'}) SET r.payload=$payload",
                        params([(
                            "payload",
                            str_value(format!("{iteration}:{}", "αβγδεζηθ".repeat(1500))),
                        )]),
                    )?;
                    Ok(())
                })
                .unwrap();
            store.db.checkpoint_if_pending().unwrap();
        }
        let before = stage.pending.0.metadata().unwrap().len();
        let expected = store
            .read(|c| Ok(c.query("MATCH (r:CodeRepo) RETURN properties(r)")?.rows))
            .unwrap();
        stage.publish_with_policy(FORCE_COMPACTION).unwrap();
        assert!(
            path.metadata().unwrap().len() < before,
            "native compact clone must replace bloated pending file"
        );
        let reader = read_snapshot(&path).unwrap();
        assert_eq!(
            reader
                .read(|c| Ok(c.query("MATCH (r:CodeRepo) RETURN properties(r)")?.rows))
                .unwrap(),
            expected
        );
        reader.read(|c| {
            let rows=c.query_with_params("MATCH (e:CodeEmbeddingD3) SEARCH e IN (VECTOR INDEX code_embedding_d3 FOR $query LIMIT 1) SCORE AS score RETURN e.key,e.embedding",params([("query",vector_value(&[0.125,-0.5,0.75])?)]))?.rows;
            assert_eq!(rows.len(),1);assert_eq!(rows[0][0],str_value("vector"));assert_eq!(super::super::vector_f32(&rows[0][1])?,&[0.125,-0.5,0.75]);Ok(())
        }).unwrap();
        assert!(!adjacent(&path, ".chaos-compact").exists());
        assert_eq!(
            adjacent(&path, ".chaos-writer.lock")
                .metadata()
                .unwrap()
                .len(),
            24
        );
    }

    #[test]
    fn compaction_failure_and_abandoned_staging_keep_old_snapshot() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("code.rl");
        let stage = StagedCode::open(&path, false).unwrap();
        insert(stage.store(), "first");
        stage.publish().unwrap();
        let before = fs::read(&path).unwrap();
        let mut stage = StagedCode::open(&path, false).unwrap();
        stage.baseline = None; // Exercise the establishing clone independently of graph size.
        insert(stage.store(), "second");
        // Destination is no longer available. Native clone fails before
        // publication; the prior complete file remains readable.
        let compact = adjacent(&path, ".chaos-compact");
        fs::create_dir(&compact).unwrap();
        fs::write(compact.join("code.rl"), b"unfinished clone").unwrap();
        assert!(stage.publish_with_policy(FORCE_COMPACTION).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(count(&read_snapshot(&path).unwrap()), 1);
        let stage = StagedCode::open(&path, false).unwrap();
        assert!(
            !compact.exists(),
            "next lock holder must recover abandoned compact staging"
        );
        insert(stage.store(), "third");
        stage.publish().unwrap();
        assert_eq!(count(&read_snapshot(&path).unwrap()), 2);
    }

    #[test]
    fn compaction_baseline_is_only_an_advisory_record() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lock");
        let mut lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        assert_eq!(read_baseline(&mut lock, Some(40)), None);
        remember_baseline(&mut lock, 40, 20);
        assert_eq!(read_baseline(&mut lock, Some(40)), Some(20));
        assert_eq!(
            read_baseline(&mut lock, Some(41)),
            None,
            "restored different generation must ignore stale heuristic"
        );
        let before = fs::read(&path).unwrap();
        let mut readonly = File::open(&path).unwrap();
        remember_baseline(&mut readonly, 50, 10); // injected metadata write error cannot fail publication
        assert_eq!(fs::read(&path).unwrap(), before);
        fs::write(&path, b"partial").unwrap();
        assert_eq!(read_baseline(&mut lock, Some(40)), None);
    }

    #[cfg(unix)]
    #[test]
    fn compact_work_directory_is_private_from_creation() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("compact");
        let directory = CompactDirectory::create(path.clone()).unwrap();
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
        drop(directory);
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn no_successful_write_preserves_published_generation_and_read_cache() {
        use super::super::read_cache::SnapshotCache;
        use std::sync::Arc;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("code.rl");
        let initial = StagedCode::open(&path, false).unwrap();
        // Schema creation alone is sufficient to publish a new database.
        initial.publish().unwrap();
        let cache = SnapshotCache::default();
        let reader = cache.open(&path).unwrap();
        let before = fs::read(&path).unwrap();
        let stage = StagedCode::open(&path, false).unwrap();
        assert_eq!(count(stage.store()), 0);
        stage.publish().unwrap();
        assert!(
            Arc::ptr_eq(&reader, &cache.open(&path).unwrap()),
            "read-only staging replaced the generation"
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        let stage = StagedCode::open(&path, false).unwrap();
        let failed: Result<()> = stage.store().write(|c| {
            c.query("CREATE (:CodeRepo {id:'failed',root_path:'/failed'})")?;
            anyhow::bail!("injected rollback");
        });
        assert!(failed.is_err());
        stage.publish().unwrap();
        assert!(
            Arc::ptr_eq(&reader, &cache.open(&path).unwrap()),
            "rolled-back write replaced the generation"
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        let stage = StagedCode::open(&path, false).unwrap();
        stage
            .store()
            .ensure_vector_index(super::super::VectorKind::Chunk, 3)
            .unwrap();
        stage.publish().unwrap();
        let updated = cache.open(&path).unwrap();
        assert!(
            !Arc::ptr_eq(&reader, &updated),
            "successful schema write did not publish"
        );
        assert!(updated
            .read(|c| super::super::VectorKind::Chunk.exists(c, 3))
            .unwrap());
        StagedCode::open(&path, true).unwrap().publish().unwrap();
        let reset = cache.open(&path).unwrap();
        assert!(
            !Arc::ptr_eq(&updated, &reset),
            "schema reset did not publish"
        );
        assert!(!reset
            .read(|c| super::super::VectorKind::Chunk.exists(c, 3))
            .unwrap());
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
        let mut stage = StagedCode::open(&path, false).unwrap();
        stage.baseline = None;
        insert(stage.store(), "second");
        assert_eq!(count(&reader), 1);
        stage.publish_with_policy(FORCE_COMPACTION).unwrap();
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
        // A killed native clone can leave an incomplete regular file in its
        // private work directory in addition to the pending generation.
        let compact = adjacent(&path, ".chaos-compact");
        fs::create_dir(&compact).unwrap();
        fs::write(compact.join("code.rl"), b"partial clone").unwrap();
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
        assert!(
            !adjacent(&path, ".chaos-compact").exists(),
            "next lock holder must remove killed clone staging"
        );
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
        first.publish_with_policy(FORCE_COMPACTION).unwrap();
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
