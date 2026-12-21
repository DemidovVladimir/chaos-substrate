#![cfg(unix)]

use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

const FAKE_CHAOS: &str = r#"#!/bin/sh
{
  printf 'chaos'
  printf ' <%s>' "$@"
  printf '\n'
} >> "$FIXTURE_LOG"
case " $* " in
  *" doctor "*) exit "${FIXTURE_DOCTOR_STATUS:-0}" ;;
esac
"#;

fn executable(path: &Path, script: &str) {
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

struct Fixture {
    dir: TempDir,
    root: PathBuf,
    tools: PathBuf,
    config: PathBuf,
    default_bin: PathBuf,
    log: PathBuf,
}

impl Fixture {
    fn new(storage: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("checkout");
        let tools = dir.path().join("fake-tools");
        let home = dir.path().join("home");
        for sub in [
            root.join("bin"),
            root.join("src"),
            root.join("migrations"),
            root.join("target/release"),
            tools.clone(),
            home,
        ] {
            fs::create_dir_all(sub).unwrap();
        }
        executable(&root.join("bin/chaos"), include_str!("../bin/chaos"));
        let default_bin = root.join("target/release/chaos");
        executable(&default_bin, FAKE_CHAOS);
        File::open(&default_bin)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        fs::write(root.join("src/newer.rs"), "new source").unwrap();
        fs::write(root.join("Cargo.toml"), "").unwrap();
        fs::write(root.join("Cargo.lock"), "").unwrap();
        let config = root.join("chaos-substrate.toml");
        fs::write(
            &config,
            format!(
                "[storage]\n{storage}\n[embedding]\nprovider = \"ollama\"\nmodel = \"fixture-model:latest\"\ndimensions = 768\n"
            ),
        )
        .unwrap();
        executable(&tools.join("release-template"), FAKE_CHAOS);
        executable(
            &tools.join("cargo"),
            r#"#!/bin/sh
printf 'cargo <%s>\n' "$*" >> "$FIXTURE_LOG"
mkdir -p target/release
cp "$FIXTURE_TOOLS/release-template" target/release/chaos
"#,
        );
        for tool in ["docker", "claude"] {
            executable(
                &tools.join(tool),
                &format!(
                    "#!/bin/sh\n{{ printf '{tool}'; printf ' <%s>' \"$@\"; printf '\\n'; }} >> \"$FIXTURE_LOG\"\n"
                ),
            );
        }
        executable(
            &tools.join("ollama"),
            r#"#!/bin/sh
{ printf 'ollama'; printf ' <%s>' "$@"; printf '\n'; } >> "$FIXTURE_LOG"
case "$1" in
  show) exit "${FIXTURE_MODEL_MISSING:-0}" ;;
  list)
    printf '%s\n' "${FIXTURE_MODEL_LIST:-}"
    exit "${FIXTURE_LIST_STATUS:-0}"
    ;;
esac
"#,
        );
        executable(&tools.join("curl"), "#!/bin/sh\nexit 0\n");
        let log = dir.path().join("calls.log");
        Self {
            dir,
            root,
            tools,
            config,
            default_bin,
            log,
        }
    }

    fn run(&self, args: &[&str], variables: &[(&str, &str)]) -> (Output, String) {
        fs::write(&self.log, "").unwrap();
        let output = Command::new(self.root.join("bin/chaos"))
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", self.tools.display()))
            .env("HOME", self.dir.path().join("home"))
            .env("FIXTURE_LOG", &self.log)
            .env("FIXTURE_TOOLS", &self.tools)
            .envs(variables.iter().copied())
            .current_dir(self.dir.path())
            .args(args)
            .output()
            .unwrap();
        (output, fs::read_to_string(&self.log).unwrap())
    }

    fn success(&self, args: &[&str], variables: &[(&str, &str)]) -> String {
        let (output, calls) = self.run(args, variables);
        assert!(
            output.status.success(),
            "{}\n{calls}",
            String::from_utf8_lossy(&output.stderr)
        );
        calls
    }
}

#[test]
fn normal_invocation_keeps_existing_release_even_when_source_is_newer() {
    let fixture = Fixture::new("");
    let before = fs::metadata(&fixture.default_bin)
        .unwrap()
        .modified()
        .unwrap();
    let calls = fixture.success(&["feature", "question", "--no-persist"], &[]);
    assert!(!calls.contains("cargo"), "{calls}");
    assert!(
        calls.contains("<feature> <question> <--no-persist>"),
        "{calls}"
    );
    assert_eq!(
        fs::metadata(&fixture.default_bin)
            .unwrap()
            .modified()
            .unwrap(),
        before
    );
}

#[test]
fn default_release_builds_only_when_missing_or_forced() {
    let fixture = Fixture::new("");
    fs::remove_file(&fixture.default_bin).unwrap();
    assert!(fixture
        .success(&["index"], &[])
        .contains("cargo <build --release>"));
    assert!(!fixture.success(&["index"], &[]).contains("cargo"));
    assert!(fixture
        .success(&["index"], &[("CHAOS_FORCE_BUILD", "1")])
        .contains("cargo <build --release>"));
}

#[test]
fn existing_default_release_with_missing_execute_permission_is_preserved() {
    let fixture = Fixture::new("");
    fs::set_permissions(&fixture.default_bin, fs::Permissions::from_mode(0o600)).unwrap();
    let (output, calls) = fixture.run(&["index"], &[]);
    assert!(!output.status.success());
    assert!(!calls.contains("cargo"), "{calls}");
}

#[test]
fn custom_release_stays_pinned_even_with_force_and_missing_release_fails() {
    let fixture = Fixture::new("");
    let custom = fixture.dir.path().join("pinned release");
    executable(&custom, FAKE_CHAOS);
    File::open(&custom)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
    let custom = custom.to_str().unwrap();
    for force in ["0", "1"] {
        let calls = fixture.success(
            &["feature", "question"],
            &[("CHAOS_BIN", custom), ("CHAOS_FORCE_BUILD", force)],
        );
        assert!(!calls.contains("cargo"), "{calls}");
    }
    fs::remove_file(custom).unwrap();
    let (output, calls) = fixture.run(&["feature", "question"], &[("CHAOS_BIN", custom)]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("CHAOS_BIN"));
    assert!(!calls.contains("cargo"), "{calls}");
}

#[test]
fn postgres_doctor_checks_installed_model_and_schema_without_modifying_either() {
    let fixture = Fixture::new("database_url = \"postgres://fixture\"");
    let calls = fixture.success(&["doctor"], &[]);
    assert!(
        calls.contains("ollama <show> <fixture-model:latest>"),
        "{calls}"
    );
    assert!(calls.contains("docker <compose> <up> <-d>"), "{calls}");
    assert!(calls.contains("<doctor>"), "{calls}");
    for forbidden in ["cargo", "<migrate>", "<pull>"] {
        assert!(!calls.contains(forbidden), "{calls}");
    }
    let calls = fixture.success(&["doctor"], &[("CHAOS_NO_DOCKER", "1")]);
    assert!(!calls.contains("docker"), "{calls}");
}

#[test]
fn relate_doctor_skips_docker_and_migration_even_with_literal_toml_quotes() {
    let fixture = Fixture::new("backend = 'relate' # embedded storage\npath = 'code.rl'");
    let calls = fixture.success(&["doctor"], &[]);
    assert!(calls.contains("<doctor>"), "{calls}");
    for forbidden in ["cargo", "docker", "<migrate>", "<pull>"] {
        assert!(!calls.contains(forbidden), "{calls}");
    }
}

#[test]
fn missing_model_and_explicit_setup_still_pull() {
    let fixture = Fixture::new("");
    let calls = fixture.success(
        &["doctor"],
        &[
            ("FIXTURE_MODEL_MISSING", "1"),
            ("CHAOS_EMBED_MODEL", "override:tag"),
        ],
    );
    assert!(calls.contains("ollama <show> <override:tag>"), "{calls}");
    assert!(calls.contains("ollama <pull> <override:tag>"), "{calls}");
    assert!(!calls.contains("<migrate>"), "{calls}");
    let calls = fixture.success(&["ollama-setup"], &[]);
    assert!(
        calls.contains("ollama <pull> <fixture-model:latest>"),
        "{calls}"
    );
}

#[test]
fn routine_doctor_never_pulls_when_model_presence_is_uncertain() {
    let fixture = Fixture::new("");
    let calls = fixture.success(
        &["doctor"],
        &[
            ("FIXTURE_MODEL_MISSING", "1"),
            (
                "FIXTURE_MODEL_LIST",
                "NAME ID SIZE MODIFIED\nfixture-model:latest 123 1GB today",
            ),
            ("CHAOS_EMBED_MODEL", "fixture-model"),
        ],
    );
    assert!(calls.contains("ollama <list>"), "{calls}");
    assert!(!calls.contains("<pull>"), "{calls}");
    let (output, calls) = fixture.run(
        &["doctor"],
        &[("FIXTURE_MODEL_MISSING", "1"), ("FIXTURE_LIST_STATUS", "1")],
    );
    assert!(!output.status.success());
    assert!(!calls.contains("<pull>"), "{calls}");
}

#[test]
fn explicit_doctor_config_is_forwarded_without_service_setup() {
    let fixture = Fixture::new("");
    let selected = fixture.dir.path().join("other.toml");
    let selected = selected.to_str().unwrap();
    let calls = fixture.success(&["doctor", "--config", selected], &[]);
    assert!(
        calls.contains(&format!("<doctor> <--config> <{selected}>")),
        "{calls}"
    );
    assert!(!calls.contains("docker"), "{calls}");
    assert!(!calls.contains("ollama"), "{calls}");
    assert!(!calls.contains("<migrate>"), "{calls}");
}

#[test]
fn bootstrap_remains_explicit_setup() {
    let fixture = Fixture::new("backend = \"relate\"\npath = \"code.rl\"");
    let calls = fixture.success(&["bootstrap"], &[]);
    assert!(calls.contains("<migrate>"), "{calls}");
    assert!(calls.contains("<doctor>"), "{calls}");
    assert!(!calls.contains("docker"), "{calls}");
    assert!(fixture
        .dir
        .path()
        .join("home/.local/bin/chaos")
        .is_symlink());
}

#[test]
fn claude_registration_selects_direct_backend_or_explicit_shared_proxy() {
    let postgres = Fixture::new("");
    let calls = postgres.success(&["claude-code-add", "local"], &[]);
    assert!(
        calls.contains(
            "<--env> <DATABASE_URL=postgres://chaos:chaos@localhost:54329/chaos_substrate>"
        ),
        "{calls}"
    );
    assert!(calls.contains("<mcp>"), "{calls}");

    let relate = Fixture::new("backend = \"relate\"\npath = \"code.rl\"");
    let inherited = [("DATABASE_URL", "postgres://unrelated")];
    let calls = relate.success(&["claude-code-add", "project"], &inherited);
    assert!(!calls.contains("DATABASE_URL"), "{calls}");
    assert!(
        calls.contains(&format!(
            "<--config> <{}> <mcp>",
            relate.config.canonicalize().unwrap().display()
        )),
        "{calls}"
    );
    let calls = relate.success(
        &["claude-code-add", "user"],
        &[("CHAOS_MCP_SOCKET", "/tmp/private/code.sock")],
    );
    assert!(
        calls.contains("<mcp-proxy> <--socket> </tmp/private/code.sock>"),
        "{calls}"
    );
    assert!(!calls.contains("DATABASE_URL"), "{calls}");
    assert!(!calls.contains("<--config>"), "{calls}");
}

#[test]
fn doctor_reports_binary_failure_without_migrating() {
    let fixture = Fixture::new("");
    let (output, calls) = fixture.run(&["doctor"], &[("FIXTURE_DOCTOR_STATUS", "2")]);
    assert_eq!(output.status.code(), Some(2));
    assert!(!calls.contains("<migrate>"), "{calls}");
}

#[test]
fn default_project_registry_routes_normal_commands_without_starting_postgres() {
    let fixture = Fixture::new("");
    let routes = fixture
        .dir
        .path()
        .join("home/.config/chaos-substrate/routes.toml");
    fs::create_dir_all(routes.parent().unwrap()).unwrap();
    fs::write(&routes, "").unwrap();
    for args in [
        &["doctor"][..],
        &["--repo", "app", "feature", "question"][..],
        &["mcp"][..],
    ] {
        let calls = fixture.success(args, &[]);
        assert!(
            calls.contains(&format!("<--routes> <{}>", routes.display())),
            "{calls}"
        );
        assert!(!calls.contains("docker"), "{calls}");
    }
    let calls = fixture.success(
        &["doctor"],
        &[("CHAOS_CONFIG", fixture.config.to_str().unwrap())],
    );
    assert!(calls.contains("<--config>"), "{calls}");
    assert!(!calls.contains("<--routes>"), "{calls}");
    let calls = fixture.success(
        &[
            "feature",
            "question",
            "--config",
            fixture.config.to_str().unwrap(),
        ],
        &[],
    );
    assert!(calls.contains("<--config>"), "{calls}");
    assert!(!calls.contains("<--routes>"), "{calls}");
}

#[test]
fn routed_wrapper_uses_existing_private_socket_for_mcp_and_project_registration() {
    let fixture = Fixture::new("");
    let routes = fixture
        .dir
        .path()
        .join("home/.config/chaos-substrate/routes.toml");
    fs::create_dir_all(routes.parent().unwrap()).unwrap();
    fs::write(&routes, "").unwrap();
    let socket = fixture
        .dir
        .path()
        .join("home/.local/share/chaos-substrate/global/mcp.sock");
    fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let short = tempfile::Builder::new()
        .prefix("route-sock-")
        .tempdir_in("/tmp")
        .unwrap();
    let link = short.path().join("dir");
    std::os::unix::fs::symlink(socket.parent().unwrap(), &link).unwrap();
    let _listener = std::os::unix::net::UnixListener::bind(link.join("mcp.sock")).unwrap();
    for args in [&["mcp"][..], &["claude-code-add", "project"][..]] {
        let calls = fixture.success(args, &[]);
        assert!(
            calls.contains(&format!("<mcp-proxy> <--socket> <{}>", socket.display())),
            "{calls}"
        );
        assert!(!calls.contains("DATABASE_URL"), "{calls}");
    }
    let tracked: serde_json::Value = serde_json::from_str(include_str!("../.mcp.json")).unwrap();
    assert!(tracked["mcpServers"]["chaos-substrate"]["env"]
        .get("DATABASE_URL")
        .is_none());
}
