use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const FIRST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECOND: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const VERSION: &str = "2025-11-25";
const SENTENCE: &str = "Kite deployments require an independent reviewer.";

struct Server {
    child: Child,
    url: String,
    agent: ureq::Agent,
}

impl Server {
    fn start(vault: &Path, tokens: &Path) -> Self {
        let mut child = serve(vault, tokens).stderr(Stdio::piped()).spawn().unwrap();
        let mut stderr = BufReader::new(child.stderr.take().unwrap());
        let mut line = String::new();
        stderr.read_line(&mut line).unwrap();
        let url = line
            .trim_end()
            .strip_prefix("chaos-kb MCP HTTP: ")
            .filter(|url| url.starts_with("http://127.0.0.1:") && url.ends_with("/mcp"));
        if url.is_none() {
            let _ = child.kill();
            let _ = child.wait();
            panic!("no loopback MCP endpoint: {line}");
        }
        child.stderr = Some(stderr.into_inner());
        Self {
            child,
            url: url.unwrap().to_string(),
            agent: ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(30)))
                .build()
                .new_agent(),
        }
    }

    fn post(&self, token: Option<&str>, headers: &[(&str, &str)], body: &Value) -> (u16, String) {
        let mut req = self
            .agent
            .post(&self.url)
            .header("Content-Type", "application/json");
        if let Some(token) = token {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        for &(name, value) in headers {
            req = req.header(name, value);
        }
        let mut response = req.send(body.to_string()).unwrap();
        assert_eq!(response.headers()["Cache-Control"], "no-store");
        let status = response.status().as_u16();
        (status, response.body_mut().read_to_string().unwrap())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn serve(vault: &Path, tokens: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_chaos-kb"));
    command
        .env_remove("CHAOS_KB_VAULT")
        .env_remove("CHAOS_KB_INSTANCE");
    command
        .args([
            "--vault",
            &format!("personal={}", vault.display()),
            "mcp-http",
        ])
        .args(["--port", "0", "--tokens"])
        .arg(tokens);
    command
}

fn credentials(path: &Path, tokens: &[&str]) {
    let hashes = tokens
        .iter()
        .map(|token| blake3::hash(token.as_bytes()).to_hex().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let new = path.with_extension("new");
    fs::write(&new, hashes).unwrap();
    fs::rename(new, path).unwrap();
}

fn rpc(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 12, "method": method, "params": params})
}

#[test]
fn authenticates_each_request_and_serves_the_same_nine_tools() {
    let vault = tempfile::tempdir().unwrap();
    let secrets = tempfile::tempdir().unwrap();
    let file = secrets.path().join("tokens");
    credentials(&file, &[FIRST, SECOND]);
    let mut server = Server::start(vault.path(), &file);
    let accept = ("Accept", "application/json, text/event-stream");
    let headers = [accept, ("MCP-Protocol-Version", VERSION)];
    let hello = rpc(
        "initialize",
        json!({
            "protocolVersion": VERSION, "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}
        }),
    );

    let start = Instant::now();
    let denied = server.post(None, &[accept], &hello);
    assert_eq!(denied.0, 401);
    assert!(!denied.1.contains("chaos-kb"));
    assert!(start.elapsed() >= Duration::from_millis(100));

    let mut older_hello = hello.clone();
    older_hello["params"]["protocolVersion"] = json!("2025-06-18");
    let (status, body) = server.post(Some(FIRST), &[accept], &older_hello);
    assert_eq!(status, 200);
    let reply: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
    let ping = rpc("ping", json!({}));
    assert_eq!(
        server
            .post(
                Some(FIRST),
                &[accept, ("MCP-Protocol-Version", "2025-06-18")],
                &ping
            )
            .0,
        200,
    );

    let (status, body) = server.post(Some(FIRST), &[accept], &hello);
    assert_eq!(status, 200);
    let reply: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(reply["result"]["protocolVersion"], VERSION);
    let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(
        server.post(Some(FIRST), &headers, &initialized),
        (202, String::new())
    );

    let list = rpc("tools/list", json!({}));
    let (status, body) = server.post(Some(FIRST), &headers, &list);
    assert_eq!(status, 200);
    let reply: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(reply["result"]["tools"].as_array().unwrap().len(), 9);

    let remember = rpc(
        "tools/call",
        json!({"name": "kb_remember", "arguments": {
            "text": SENTENCE, "topic": "Kite", "words": "approval deployment", "about": ["Project: Kite"]
        }}),
    );
    assert_eq!(server.post(Some(FIRST), &headers, &remember).0, 200);
    assert!(!denied.1.contains(vault.path().to_str().unwrap()));
    let read = rpc(
        "tools/call",
        json!({"name": "kb_read", "arguments": {"topics": ["Kite"]}}),
    );
    assert!(
        server
            .post(Some(SECOND), &headers, &read)
            .1
            .contains(SENTENCE)
    );
    let other = rpc(
        "tools/call",
        json!({"name": "kb_read", "arguments": {
            "instance": "molecule", "topics": ["Kite"]
        }}),
    );
    let refusal: Value =
        serde_json::from_str(&server.post(Some(SECOND), &headers, &other).1).unwrap();
    assert_eq!(refusal["result"]["isError"], true);
    assert!(!refusal.to_string().contains(SENTENCE));

    credentials(&file, &[SECOND]);
    assert_eq!(server.post(Some(FIRST), &headers, &read), denied);
    assert!(
        server
            .post(Some(SECOND), &headers, &read)
            .1
            .contains(SENTENCE)
    );
    assert_eq!(
        server
            .agent
            .get(&server.url)
            .header("Authorization", format!("Bearer {SECOND}"))
            .header("Accept", "text/event-stream")
            .header("MCP-Protocol-Version", VERSION)
            .call()
            .unwrap()
            .status(),
        405
    );

    let _ = server.child.kill();
    let _ = server.child.wait();
    let mut log = String::new();
    server
        .child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut log)
        .unwrap();
    for secret in [FIRST, SECOND, SENTENCE, vault.path().to_str().unwrap()] {
        assert!(!log.contains(secret));
    }
}

#[test]
fn refuses_extra_vaults_and_invalid_http_messages() {
    let vault = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let secrets = tempfile::tempdir().unwrap();
    let file = secrets.path().join("tokens");
    credentials(&file, &[FIRST]);

    let child = serve(vault.path(), &file)
        .args(["--vault", &format!("work={}", other.path().display())])
        .output()
        .unwrap();
    assert!(!child.status.success());
    assert!(String::from_utf8_lossy(&child.stderr).contains("one vault named personal"));

    let server = Server::start(vault.path(), &file);
    let accept = ("Accept", "application/json, text/event-stream");
    let headers = [accept, ("MCP-Protocol-Version", VERSION)];
    let ping = rpc("ping", json!({}));
    assert_eq!(server.post(Some(FIRST), &[accept], &ping).0, 400);
    assert_eq!(
        server
            .post(
                Some(FIRST),
                &[accept, ("MCP-Protocol-Version", "2099-01-01")],
                &ping
            )
            .0,
        400
    );
    assert_eq!(
        server
            .post(Some(FIRST), &[("Accept", "text/plain"), headers[1]], &ping)
            .0,
        406
    );
    assert_eq!(
        server
            .post(
                Some(FIRST),
                &[accept, headers[1], ("Origin", "https://other.example")],
                &ping
            )
            .0,
        403
    );
    assert_eq!(server.post(Some(FIRST), &headers, &json!([ping])).0, 400);

    let host = server
        .url
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix("/mcp")
        .unwrap();
    for (wanted, request_headers) in [
        (413, format!("Host: {host}\r\nContent-Length: 2000000\r\n")),
        (
            400,
            format!("Host: {host}\r\nContent-Length: 0\r\nContent-Length: 2\r\n"),
        ),
        (403, "Host: other.example\r\n".to_string()),
    ] {
        let mut socket = TcpStream::connect(host).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(socket, "POST /mcp HTTP/1.1\r\n{request_headers}\r\n").unwrap();
        let mut reply = String::new();
        socket.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with(&format!("HTTP/1.1 {wanted} ")), "{reply}");
    }
}
