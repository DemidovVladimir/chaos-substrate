//! Publish a snapshot only after every original database has been copied and
//! opened. A copy reads one file generation even if a writer swaps in a new one.

use super::cli::Settings;
use crate::adapters::store::Store;
use crate::ports::Facts;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn snapshot(settings: &Settings, destination: &Path) -> Result<Value> {
    let instances = settings.instances()?;
    let destination = destination
        .canonicalize()
        .context("opening the backup destination")?;
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let stage = tempfile::Builder::new()
        .prefix(".partial-")
        .tempdir_in(&destination)
        .context("creating a private backup directory")?;
    let mut counts = BTreeMap::new();
    for instance in instances.all() {
        let vault = stage.path().join(&instance.name);
        let copy = Store::file(&vault);
        let folder = copy.parent().context("locating the database directory")?;
        fs::create_dir(&vault)
            .with_context(|| format!("creating the backup folder for {}", instance.name))?;
        fs::create_dir(folder)?;
        let bytes = fs::copy(Store::file(&instance.vault), &copy)
            .with_context(|| format!("copying {} database", instance.name))?;
        ensure!(bytes > 0, "{} database is empty", instance.name);
        let count = Store::new(&vault)?
            .all()
            .with_context(|| format!("verifying {} backup", instance.name))?
            .len();
        File::open(&copy)?.sync_all()?;
        File::open(folder)?.sync_all()?;
        File::open(&vault)?.sync_all()?;
        counts.insert(&instance.name, count);
    }

    let suffix = stage
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix(".partial-"))
        .context("reading the backup directory suffix")?;
    let snapshot = destination.join(format!("snapshot-{seconds}-{suffix}"));
    ensure!(!snapshot.exists(), "backup snapshot already exists");
    File::open(stage.path())?.sync_all()?;
    fs::rename(stage.path(), &snapshot).context("publishing the backup")?;
    let _ = stage.keep();
    File::open(&destination)?.sync_all()?;
    Ok(json!({"snapshot": snapshot, "facts": counts}))
}
