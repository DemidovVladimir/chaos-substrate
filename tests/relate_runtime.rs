//! The public CLI must support a Relate-only configuration without PostgreSQL.
use chaos_substrate::adapters::relate_store::snapshot::read_snapshot;
use std::{fs, path::Path, process::Command};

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

#[test]
fn relate_only_migration_uses_config_relative_path_and_is_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("settings.toml");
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
