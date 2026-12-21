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
    os::unix::fs::{symlink, FileTypeExt, MetadataExt, PermissionsExt},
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
        Self::start_at(socket, &std::env::current_dir().unwrap())
    }

    fn start_at(socket: &Path, cwd: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_chaos"))
            .arg("mcp-proxy")
            .arg("--socket")
            .arg(socket)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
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
        .env_remove("DATABASE_URL")
        .env("RUST_LOG", "debug");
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
            && std::os::unix::net::UnixStream::connect(socket).is_ok()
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
async fn shared_clients_resolve_default_repository_and_relative_paths_independently() {
    let tmp = tempfile::Builder::new()
        .prefix("chaos-shared-cwd-")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let config = config(tmp.path());
    let db = tmp.path().join("code.rl");
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    publish(&db, &a).await;
    publish(&db, &b).await;
    let socket = tmp.path().join("private").join("mcp.sock");
    let _server = start_server(&config, &socket, &tmp.path().join("server.log"));
    let mut one = Client::start_at(&socket, &a);
    let mut two = Client::start_at(&socket, &b);

    let default = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"chaos_compose","arguments":{"out":"site-default"}}});
    one.send(default.clone());
    two.send(default);
    let first = one.response();
    let second = two.response();
    assert_eq!(first["result"]["isError"], false, "{first}");
    assert_eq!(second["result"]["isError"], false, "{second}");
    assert!(a.join("site-default/index.html").is_file());
    assert!(b.join("site-default/index.html").is_file());

    one.send(compose(2, Path::new("../b"), Path::new("site-relative")));
    let relative = one.response();
    assert_eq!(relative["result"]["isError"], false, "{relative}");
    assert!(a.join("site-relative/index.html").is_file());
    assert!(!b.join("site-relative/index.html").exists());

    fs::write(
        tmp.path().join("chaos.toml"),
        "name='scope'\n[[repos]]\nalias='first'\npath='a'\n[[repos]]\nalias='second'\npath='b'\n",
    )
    .unwrap();
    two.send(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"chaos_correlations","arguments":{"project":"../chaos.toml","repos":["first","second"]}}}));
    let multi = two.response();
    assert_eq!(multi["result"]["isError"], false, "{multi}");
}
#[tokio::test]
async fn two_proxy_clients_share_generation_and_refresh_after_publish() {
    let tmp = tempfile::Builder::new()
        .prefix("chaos-shared-")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o700)).unwrap();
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
    two.send(list.clone());
    let shared_list = one.response();
    assert_eq!(shared_list, two.response());

    let mut direct = Command::new(env!("CARGO_BIN_EXE_chaos"))
        .arg("--config")
        .arg(&config)
        .arg("mcp")
        .env_remove("DATABASE_URL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    writeln!(direct.stdin.take().unwrap(), "{list}").unwrap();
    let direct = direct.wait_with_output().unwrap();
    assert!(direct.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&direct.stdout).unwrap(),
        shared_list
    );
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
    // A killed server closes existing proxies even while their host keeps
    // stdin open. A fresh server must recover the abandoned socket.
    drop(two);
    drop(server);
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = one.child.try_wait().unwrap() {
            assert!(!status.success());
            break;
        }
        assert!(
            Instant::now() < until,
            "proxy did not exit after server closed"
        );
        thread::sleep(Duration::from_millis(20));
    }
    drop(one);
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
    // Finite stdio streams are half-closed and receive their final responses.
    let mut finite = Command::new(env!("CARGO_BIN_EXE_chaos"))
        .arg("mcp-proxy")
        .arg("--socket")
        .arg(&socket)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut input = finite.stdin.take().unwrap();
        writeln!(input, "invalid JSON").unwrap();
        writeln!(input, "{}", json!({"jsonrpc":"2.0","id":7,"method":"ping"})).unwrap();
    }
    let finite = finite.wait_with_output().unwrap();
    assert!(finite.status.success());
    let responses: Vec<Value> = String::from_utf8(finite.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses[0]["error"]["code"], -32700);
    assert_eq!(responses[1]["id"], 7);
    drop(restarted);
}
#[test]
fn refuses_insecure_parent_and_unexpected_socket_file() {
    let tmp = tempfile::Builder::new()
        .prefix("chaos-shared-")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o700)).unwrap();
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
    let link = tmp.path().join("link.sock");
    symlink(&unexpected, &link).unwrap();
    assert!(!shared_command(&config, &link)
        .output()
        .unwrap()
        .status
        .success());
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read(&unexpected).unwrap(), b"do not remove");

    let existing = tmp.path().join("existing.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&existing).unwrap();
    fs::set_permissions(&existing, fs::Permissions::from_mode(0o600)).unwrap();
    let inode = fs::symlink_metadata(&existing).unwrap().ino();
    let out = shared_command(&config, &existing).output().unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("another server is listening"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::symlink_metadata(&existing).unwrap().ino(), inode);
    fs::set_permissions(&existing, fs::Permissions::from_mode(0o777)).unwrap();
    assert!(!shared_command(&config, &existing)
        .output()
        .unwrap()
        .status
        .success());
    assert!(!Command::new(env!("CARGO_BIN_EXE_chaos"))
        .arg("mcp-proxy")
        .arg("--socket")
        .arg(&existing)
        .stdin(Stdio::null())
        .output()
        .unwrap()
        .status
        .success());
    assert_eq!(fs::symlink_metadata(&existing).unwrap().ino(), inode);
}

#[tokio::test]
async fn routed_service_keeps_project_graphs_separate_and_resolves_each_call() {
    let tmp = tempfile::Builder::new()
        .prefix("chaos-routes-")
        .tempdir_in("/tmp")
        .unwrap();
    let mut roots = Vec::new();
    for name in ["one", "two"] {
        let scope = tmp.path().join(name);
        let root = scope.join("repo");
        fs::create_dir_all(&root).unwrap();
        config(&scope);
        fs::write(
            scope.join("chaos.toml"),
            format!("name='{name}'\n[[repos]]\nalias='app'\npath='repo'\n"),
        )
        .unwrap();
        publish(&scope.join("code.rl"), &root).await;
        roots.push(root);
    }
    let routes = tmp.path().join("routes.toml");
    fs::write(&routes, "[[scopes]]\nconfig='one/settings.toml'\nproject='one/chaos.toml'\n[[scopes]]\nconfig='two/settings.toml'\nproject='two/chaos.toml'\n").unwrap();
    let socket = tmp.path().join("private/mcp.sock");
    let log = tmp.path().join("routed.log");
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_chaos"))
            .args([
                "--routes",
                routes.to_str().unwrap(),
                "mcp-shared",
                "--socket",
                socket.to_str().unwrap(),
            ])
            .current_dir(tmp.path())
            .stdout(Stdio::null())
            .stderr(fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(15);
    while !socket.exists() {
        assert!(
            server.0.try_wait().unwrap().is_none(),
            "{}",
            fs::read_to_string(&log).unwrap()
        );
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(20));
    }
    let mut clients: Vec<_> = roots.iter().map(|r| Client::start_at(&socket, r)).collect();
    for client in &mut clients {
        client.send(compose(1, Path::new("app"), Path::new("site")));
        assert_eq!(client.response()["result"]["isError"], false);
    }
    assert!(roots.iter().all(|r| r.join("site/index.html").exists()));
    clients[0].send(compose(2, &roots[1], Path::new("cross-site")));
    assert_eq!(clients[0].response()["result"]["isError"], false);
    assert!(roots[0].join("cross-site/index.html").exists());
    let mut outside = Client::start_at(&socket, tmp.path());
    outside.send(compose(3, Path::new("app"), Path::new("ambiguous")));
    assert_eq!(outside.response()["result"]["isError"], true);
    clients[1].send(json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"chaos_correlations","arguments":{"repos":[roots[0],roots[1]]}}}));
    assert_eq!(clients[1].response()["result"]["isError"], true);
    let output = Command::new(env!("CARGO_BIN_EXE_chaos"))
        .args([
            "--routes",
            routes.to_str().unwrap(),
            "--repo",
            roots[0].to_str().unwrap(),
            "compose",
            "--out",
            "cli-site",
        ])
        .current_dir(&roots[1])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(roots[1].join("cli-site/index.html").exists());
}
