//! The public CLI must support a Relate-only configuration without PostgreSQL.
use chaos_substrate::adapters::relate_store::snapshot::read_snapshot;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn migrate(config: &Path, reset: bool) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_chaos"));
    command
        .arg("--config")
        .arg(config)
        .arg("migrate")
        .env_remove("DATABASE_URL")
        .current_dir(std::env::temp_dir());
    if reset {
        command.arg("--reset");
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn config_at(dir: &Path) -> std::path::PathBuf {
    let config = dir.join("settings.toml");
    fs::write(
        &config,
        r#"
[storage]
backend = "relate"
path = "data/code.rl"
[embedding]
provider = "ollama"
model = "embeddinggemma"
dimensions = 768
"#,
    )
    .unwrap();
    config
}

#[test]
fn relate_only_migration_uses_config_relative_path_and_is_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let config = config_at(tmp.path());
    let database = tmp.path().join("data/code.rl");
    migrate(&config, false);
    assert!(database.is_file());
    let before = fs::read(&database).unwrap();
    migrate(&config, false);
    assert!(
        fs::read(&database).unwrap() == before,
        "idempotent migration changed the graph"
    );
    assert!(read_snapshot(&database).is_ok());
    migrate(&config, true);
    assert!(read_snapshot(&database).is_ok());
}

#[test]
fn mcp_lists_existing_tools_without_database_server_or_graph() {
    let tmp = tempfile::tempdir().unwrap();
    let config = config_at(tmp.path());
    let mut child = Command::new(env!("CARGO_BIN_EXE_chaos"))
        .arg("--config")
        .arg(config)
        .arg("mcp")
        .env("DATABASE_URL", "postgres://unreachable@127.0.0.1:1/no_db")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let names: Vec<_> = response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    for tool in [
        "chaos_index",
        "chaos_reindex",
        "chaos_add",
        "chaos_feature",
        "chaos_compose",
        "chaos_correlations",
    ] {
        assert!(names.contains(&tool));
    }
    assert!(!tmp.path().join("data/code.rl").exists());
}

#[test]
fn dry_run_without_graph_has_no_persistent_state() {
    let tmp = tempfile::tempdir().unwrap();
    let config = config_at(tmp.path());
    let repo = tmp.path().join("repo");
    fs::create_dir(&repo).unwrap();
    fs::write(repo.join("lib.rs"), "pub fn hello() -> u32 { 42 }").unwrap();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap()
        .success());
    let output = Command::new(env!("CARGO_BIN_EXE_chaos"))
        .arg("--config")
        .arg(config)
        .arg("--repo")
        .arg(repo)
        .args(["index", "--dry-run"])
        .env("DATABASE_URL", "postgres://unreachable@127.0.0.1:1/no_db")
        .env("CHAOS_CHUNK_POLICY", "ast")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["dry_run"], true);
    assert_eq!(report["files"], 1);
    assert!(!tmp.path().join("data").exists());
}

#[tokio::test]
async fn current_reindex_can_skip_while_another_writer_stages() {
    current_delta_can_skip("reindex", false).await;
}

#[tokio::test]
async fn excluded_dirt_add_can_skip_while_another_writer_stages() {
    current_delta_can_skip("add", true).await;
}

#[tokio::test]
async fn excluded_dirt_reindex_can_skip_while_another_writer_stages() {
    current_delta_can_skip("reindex", true).await;
}

async fn current_delta_can_skip(command: &str, dirty: bool) {
    use chaos_substrate::{
        adapters::{config::IndexingConfig, relate_store::snapshot::StagedCode},
        application::index::{identify, IndexOptions},
        domain::model::Repo,
        ports::index_store::IndexStore,
    };
    use std::time::{Duration, Instant};
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("settings.toml");
    fs::write(
        &config,
        r#"
[storage]
backend = "relate"
path = "code.rl"
[embedding]
provider = "open_ai"
model = "text-embedding-3-small"
dimensions = 1536
base_url = "http://127.0.0.1:1"
"#,
    )
    .unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir(&repo).unwrap();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args([
            "-c",
            "user.name=Chaos Test",
            "-c",
            "user.email=chaos@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "fixture"
        ])
        .current_dir(&repo)
        .status()
        .unwrap()
        .success());
    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&repo)
        .output()
        .unwrap();
    let head = String::from_utf8(head.stdout).unwrap().trim().to_owned();
    let identity = identify(&repo).unwrap();
    let path = tmp.path().join("code.rl");
    let stage = StagedCode::open(&path, false).unwrap();
    let rules = IndexOptions {
        skip_dirs: IndexingConfig::default().skip_dirs,
        ..IndexOptions::default()
    }
    .listing_rules();
    stage
        .store()
        .upsert_repo(&Repo {
            id: identity.id,
            name: identity.name,
            root_path: identity.root_path,
            commit_sha: Some(head),
            worktree_paths: Some(vec![]),
            listing_rules: Some(rules.clone()),
        })
        .await
        .unwrap();
    stage.publish().unwrap();
    let before = fs::read(&path).unwrap();
    let writer = StagedCode::open(&path, false).unwrap();
    #[cfg(unix)]
    let inode = {
        use std::os::unix::fs::MetadataExt;
        path.metadata().unwrap().ino()
    };
    if dirty {
        fs::create_dir_all(repo.join("target")).unwrap();
        fs::write(repo.join("target/generated.md"), "excluded generated page").unwrap();
    }
    let spawn = || {
        Command::new(env!("CARGO_BIN_EXE_chaos"))
            .arg("--config")
            .arg(&config)
            .arg("--repo")
            .arg(&repo)
            .arg(command)
            .env("OPENAI_API_KEY", "test-no-network-needed")
            .env_remove("CHAOS_EMBED_PROVIDER")
            .env_remove("CHAOS_EMBED_MODEL")
            .env_remove("CHAOS_EMBED_DIMENSIONS")
            .env_remove("CHAOS_EMBED_BASE_URL")
            .env_remove("CHAOS_EMBED_REVISION")
            .env_remove("CHAOS_CHUNK_POLICY")
            .env_remove("CHAOS_SPLIT_COS")
            .current_dir(tmp.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let mut child = spawn();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    if child.try_wait().unwrap().is_none() {
        child.kill().unwrap();
        child.wait().unwrap();
        panic!("a current read-only {command} waited for an unrelated writer");
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    if !dirty {
        assert_eq!(report["skipped"], true);
    } else {
        assert_eq!(report["delta"]["uncommitted"], 0);
        assert_eq!(report["chunks_embedded"], 0);
        if command == "add" {
            assert_eq!(report["changed"], 0);
            assert_eq!(report["read"], 0);
            assert_eq!(report["purged"], 0);
        } else {
            assert_eq!(report["skipped"], false);
            assert_eq!(report["files"], 0);
        }
    }
    assert!(fs::read(&path).unwrap() == before);

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(path.metadata().unwrap().ino(), inode);
    }
    #[cfg(unix)]
    if command == "add" && dirty {
        // A new HEAD must wait for the writer lock even with no source changes.
        // The preceding writer then finishes that exact stamp before this add
        // acquires the lock. The pending graph must not replace its generation.
        assert!(Command::new("git")
            .args([
                "-c",
                "user.name=Chaos Test",
                "-c",
                "user.email=chaos@example.invalid",
                "commit",
                "--allow-empty",
                "-qm",
                "new stamp",
            ])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());
        let output = Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&repo)
            .output()
            .unwrap();
        let new_head = String::from_utf8(output.stdout).unwrap().trim().to_owned();
        let mut child = spawn();
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            child.try_wait().unwrap().is_none(),
            "new commit bypassed the writer lock"
        );
        writer
            .store()
            .set_repo_stamp(identity.id, Some(&new_head), &[], &rules)
            .await
            .unwrap();
        use std::os::unix::fs::MetadataExt;
        let writer_inode = path
            .with_file_name("code.rl.chaos-pending.rl")
            .metadata()
            .unwrap()
            .ino();
        writer.publish().unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["changed"], 0);
        assert_eq!(report["delta"]["head"], new_head);
        assert_eq!(
            path.metadata().unwrap().ino(),
            writer_inode,
            "racing no-op replaced the completed stamp"
        );
        return;
    }
    drop(writer);
}
