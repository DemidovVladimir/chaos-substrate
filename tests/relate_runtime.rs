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
