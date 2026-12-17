//! Stateless Streamable HTTP for one personal instance. The MCP dispatcher
//! remains shared with stdio. Everything in this module binds to loopback.

use super::cli::{self, Settings, Tool};
use super::dashboard::{Request, Response, failure, read_request, write_http_response};
use super::mcp;
use super::tools::Run;
use crate::adapters::store::Store;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::fs;
use std::io::{self, Read};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

pub const DEFAULT_PORT: u16 = 7342;
const WORKERS: usize = 8;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const UNAUTHORIZED_DELAY: Duration = Duration::from_millis(150);
const MAX_TOKEN_FILE: u64 = 16 * 1024;
const VERSIONS: [&str; 2] = [mcp::PROTOCOL_VERSION, "2025-06-18"];

pub fn serve(settings: &Settings, tokens: &Path, port: u16) -> Result<()> {
    let instances = settings.instances()?;
    let [personal] = instances.all() else {
        anyhow::bail!("mcp-http needs one vault named personal");
    };
    ensure!(
        personal.name == "personal",
        "mcp-http needs one vault named personal"
    );
    Store::new(&personal.vault)
        .map_err(|_| anyhow::anyhow!("the personal vault cannot be opened"))?;
    let tokens = tokens
        .canonicalize()
        .context("resolving the token hash file")?;
    hashes(&tokens).context("reading the token hash file")?;
    let listener =
        TcpListener::bind(("127.0.0.1", port)).context("binding MCP HTTP to loopback")?;
    let port = listener.local_addr()?.port();
    let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    for _ in 1..WORKERS {
        let listener = listener.try_clone()?;
        let tokens = tokens.clone();
        let settings = settings.clone();
        let hosts = hosts.clone();
        std::thread::spawn(move || serve_connections(listener, &tokens, &settings, &hosts));
    }
    eprintln!("chaos-kb MCP HTTP: http://127.0.0.1:{port}/mcp");
    serve_connections(listener, &tokens, settings, &hosts)
}

fn serve_connections(
    listener: TcpListener,
    tokens: &Path,
    settings: &Settings,
    hosts: &[String; 2],
) -> Result<()> {
    let run = |instance: Option<&str>, tool: &Tool| cli::execute(settings, instance, tool);
    for stream in listener.incoming() {
        let mut stream = stream.context("accepting a loopback connection")?;
        let request = read_request(&mut TimedRead(&mut stream, Instant::now()));
        let response = match request {
            Ok(request) => respond(&request, tokens, hosts, &run),
            Err(response) => response,
        };
        let headers = match response.status {
            401 => "WWW-Authenticate: Bearer\r\n",
            405 => "Allow: POST\r\n",
            _ => "",
        };
        let _ = stream.set_write_timeout(Some(REQUEST_TIMEOUT));
        let _ = write_http_response(&mut stream, &response, headers);
    }
    Ok(())
}

struct TimedRead<'a>(&'a mut TcpStream, Instant);

impl Read for TimedRead<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let left = REQUEST_TIMEOUT.saturating_sub(self.1.elapsed());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.0.set_read_timeout(Some(left))?;
        self.0.read(buffer)
    }
}

/// Read on each request so revocation takes effect with an atomic file replace.
fn hashes(path: &Path) -> Result<Vec<blake3::Hash>> {
    ensure!(
        fs::metadata(path)?.is_file(),
        "token hashes need a regular file"
    );
    let mut contents = String::new();
    fs::File::open(path)?
        .take(MAX_TOKEN_FILE + 1)
        .read_to_string(&mut contents)?;
    ensure!(
        contents.len() as u64 <= MAX_TOKEN_FILE,
        "token hash file is too large"
    );
    contents
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            blake3::Hash::from_hex(line.trim()).map_err(|_| anyhow::anyhow!("invalid token hash"))
        })
        .collect()
}

fn respond(request: &Request, tokens: &Path, hosts: &[String; 2], run: &Run) -> Response {
    if !request.host.as_deref().is_some_and(|host| {
        hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(host))
    }) || request
        .origin
        .as_deref()
        .is_some_and(|origin| !hosts.iter().any(|host| origin == format!("http://{host}")))
    {
        return failure(403, "host or origin is not allowed");
    }
    let authorized = request.bearer_hash.is_some_and(|offered| {
        hashes(tokens).is_ok_and(|allowed| {
            allowed
                .iter()
                .fold(false, |matched, hash| matched | (hash == &offered))
        })
    });
    if !authorized {
        std::thread::sleep(UNAUTHORIZED_DELAY);
        return failure(401, "authentication required");
    }
    if request.path != "/mcp" || request.query.is_some() {
        return failure(404, "not found");
    }
    let version = request.protocol_version.as_deref();
    if version.is_some_and(|version| !VERSIONS.contains(&version)) {
        return failure(400, "unsupported MCP protocol version");
    }
    if request.method != "POST" {
        return failure(405, "use POST");
    }
    if !request.content_type.as_deref().is_some_and(|kind| {
        kind.split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("application/json")
    }) {
        return failure(415, "use application/json");
    }
    if !request.accept.as_deref().is_some_and(|accept| {
        accepts(accept, "application/json") && accepts(accept, "text/event-stream")
    }) {
        return failure(406, "accept application/json and text/event-stream");
    }
    let Ok(message) = serde_json::from_slice::<Value>(&request.body) else {
        return failure(400, "the request body is not JSON");
    };
    if !valid_message(&message) {
        return failure(400, "expected one JSON-RPC message");
    }
    if message["method"] == "initialize" {
        let requested = message["params"]["protocolVersion"].as_str();
        if !requested.is_some_and(|v| VERSIONS.contains(&v)) {
            return failure(400, "unsupported initialization version");
        }
    } else if version.is_none() {
        return failure(400, "send the negotiated MCP-Protocol-Version");
    }
    match mcp::handle(&message, run) {
        Some(reply) => Response {
            status: 200,
            content_type: "application/json",
            body: reply.to_string().into_bytes(),
        },
        None => Response {
            status: 202,
            content_type: "application/json",
            body: Vec::new(),
        },
    }
}

fn accepts(accept: &str, media_type: &str) -> bool {
    accept.split(',').any(|entry| {
        let mut parts = entry.split(';').map(str::trim);
        parts
            .next()
            .is_some_and(|kind| kind.eq_ignore_ascii_case(media_type))
            && parts.filter_map(|p| p.split_once('=')).all(|(k, v)| {
                !k.eq_ignore_ascii_case("q")
                    || v.parse::<f32>()
                        .is_ok_and(|q| (0.0..=1.0).contains(&q) && q != 0.0)
            })
    })
}

fn valid_message(message: &Value) -> bool {
    let Some(object) = message.as_object() else {
        return false;
    };
    if message["jsonrpc"] != "2.0" {
        return false;
    }
    let id = object.get("id");
    let valid_id = id.is_some_and(|id| id.is_string() || id.is_i64() || id.is_u64());
    let has_result = object.contains_key("result");
    let has_error = object.contains_key("error");
    if let Some(method) = object.get("method") {
        method.as_str().is_some_and(|method| !method.is_empty())
            && (id.is_none() || valid_id)
            && !has_result
            && !has_error
    } else {
        valid_id && (has_result ^ has_error)
    }
}
