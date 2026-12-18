//! Actual local transport processes, with a disposable published graph.
#![cfg(unix)]
use chaos_substrate::{
    adapters::relate_store::snapshot::StagedCode, application::index::identify,
    domain::model::Repo, ports::index_store::IndexStore,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
struct Client {
    child: Child,
    input: ChildStdin,
    responses: Receiver<Value>,
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Client {
    fn start(socket: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_chaos"))
            .arg("mcp-proxy")
            .arg("--socket")
            .arg(socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (tx, responses) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                let Ok(value) = serde_json::from_str(&line) else {
                    break;
                };
                if tx.send(value).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            input,
            responses,
        }
    }
    fn send(&mut self, message: Value) {
        writeln!(self.input, "{message}").unwrap();
        self.input.flush().unwrap();
    }
    fn response(&self) -> Value {
        self.responses
            .recv_timeout(Duration::from_secs(15))
            .expect("proxy response")
    }
}
fn config(dir: &Path) -> PathBuf {
    let config = dir.join("settings.toml");
    fs::write(&config,"[storage]\nbackend='relate'\npath='code.rl'\n[embedding]\nprovider='ollama'\nmodel='embeddinggemma'\ndimensions=768\n").unwrap();
    config
}
fn shared_command(config: &Path, socket: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_chaos"));
    cmd.arg("--config")
        .arg(config)
        .arg("-v")
        .arg("mcp-shared")
        .arg("--socket")
        .arg(socket)
        .env_remove("DATABASE_URL");
    cmd
}
fn start_server(config: &Path, socket: &Path, log: &Path) -> Server {
    let mut child = Server(
        shared_command(config, socket)
            .stdout(Stdio::null())
            .stderr(fs::File::create(log).unwrap())
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        if fs::symlink_metadata(socket)
            .is_ok_and(|m| m.file_type().is_socket() && m.permissions().mode() & 0o077 == 0)
        {
            return child;
        }
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "server exited: {}",
            fs::read_to_string(log).unwrap()
        );
        assert!(Instant::now() < until, "server did not bind private socket");
        thread::sleep(Duration::from_millis(20));
    }
}
async fn publish(path: &Path, root: &Path) {
    let id = identify(root).unwrap();
    let stage = StagedCode::open(path, false).unwrap();
    stage
        .store()
        .upsert_repo(&Repo {
            id: id.id,
            name: id.name,
            root_path: id.root_path,
            commit_sha: None,
            worktree_paths: None,
            listing_rules: None,
        })
        .await
        .unwrap();
    stage.publish().unwrap();
}
fn compose(id: i32, repo: &Path, out: &Path) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"chaos_compose","arguments":{"repo":repo,"out":out}}})
}
#[tokio::test]
async fn two_proxy_clients_share_generation_and_refresh_after_publish() {
    let tmp = tempfile::Builder::new()
        .prefix("chaos-shared-")
        .tempdir_in("/tmp")
        .unwrap();
    let config = config(tmp.path());
    let db = tmp.path().join("code.rl");
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    publish(&db, &a).await;
    let socket = tmp.path().join("private").join("mcp.sock");
    let log = tmp.path().join("server.log");
    let server = start_server(&config, &socket, &log);
    let mut one = Client::start(&socket);
    let mut two = Client::start(&socket);
    let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    one.send(list.clone());
    two.send(list);
    assert_eq!(one.response(), two.response());
    one.send(compose(2, &a, &tmp.path().join("a1")));
    two.send(compose(2, &a, &tmp.path().join("a2")));
    assert_eq!(one.response()["result"]["isError"], false);
    assert_eq!(two.response()["result"]["isError"], false);
    one.send(compose(3, &b, &tmp.path().join("b1")));
    assert_eq!(one.response()["result"]["isError"], true);
    publish(&db, &b).await;
    one.send(compose(4, &b, &tmp.path().join("b1")));
    two.send(compose(4, &b, &tmp.path().join("b2")));
    assert_eq!(one.response()["result"]["isError"], false);
    assert_eq!(two.response()["result"]["isError"], false);
    let duplicate = shared_command(&config, &socket).output().unwrap();
    assert!(!duplicate.status.success());
    one.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    one.send(json!({"jsonrpc":"2.0","id":5,"method":"ping"}));
    assert_eq!(one.response()["id"], 5);
    drop(one);
    drop(two);
    drop(server);
    assert_eq!(
        fs::read_to_string(&log)
            .unwrap()
            .matches("opened shared code snapshot")
            .count(),
        2,
        "two clients must open exactly one read-only handle for each generation"
    );
    let restarted = start_server(&config, &socket, &tmp.path().join("restart.log"));
    let mut client = Client::start(&socket);
    client.send(json!({"jsonrpc":"2.0","id":6,"method":"ping"}));
    assert_eq!(client.response()["id"], 6);
    drop(client);
    drop(restarted);
}
#[test]
fn refuses_insecure_parent_and_unexpected_socket_file() {
    let tmp = tempfile::Builder::new()
        .prefix("chaos-shared-")
        .tempdir_in("/tmp")
        .unwrap();
    let config = config(tmp.path());
    let public = tmp.path().join("public");
    fs::create_dir(&public).unwrap();
    fs::set_permissions(&public, fs::Permissions::from_mode(0o755)).unwrap();
    let out = shared_command(&config, &public.join("mcp.sock"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("private"));
    let unexpected = tmp.path().join("unexpected.sock");
    fs::write(&unexpected, b"do not remove").unwrap();
    let out = shared_command(&config, &unexpected).output().unwrap();
    assert!(!out.status.success());
    assert_eq!(fs::read(&unexpected).unwrap(), b"do not remove");
    let out = Command::new(env!("CARGO_BIN_EXE_chaos"))
        .arg("mcp-proxy")
        .arg("--socket")
        .arg(&unexpected)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_eq!(fs::read(&unexpected).unwrap(), b"do not remove");
}
