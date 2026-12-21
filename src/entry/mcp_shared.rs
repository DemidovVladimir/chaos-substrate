//! Opt-in, owner-only local transport for shared MCP services.
use super::{cli::Services, mcp};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    net::Shutdown,
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader as AsyncBufReader},
    net::{UnixListener, UnixStream},
};

// A socketpair supplies the effective user ID through kernel peer credentials
// without a platform-specific unsafe call or external process.
fn current_uid() -> Result<u32> {
    let (stream, _peer) = UnixStream::pair()?;
    Ok(stream.peer_cred()?.uid())
}

fn private_owner(meta: &fs::Metadata, uid: u32) -> bool {
    meta.uid() == uid && meta.mode() & 0o077 == 0
}

fn private_socket_path(path: &Path, uid: u32, create: bool) -> Result<PathBuf> {
    let name = path
        .file_name()
        .context("expected a Unix socket filename")?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if create && !parent.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    let meta = fs::symlink_metadata(parent).context("inspect private socket directory")?;
    ensure!(
        meta.is_dir() && private_owner(&meta, uid),
        "socket directory must be private and owned by the current user: {}",
        parent.display()
    );
    Ok(parent.canonicalize()?.join(name))
}

fn socket_metadata(path: &Path, uid: u32) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.file_type().is_socket() && private_owner(&meta, uid),
                "expected a private socket owned by the current user: {}",
                path.display()
            );
            Ok(Some(meta))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn socket_lock(path: &Path, uid: u32) -> Result<File> {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    let path = PathBuf::from(name);
    match fs::symlink_metadata(&path) {
        Ok(meta) => ensure!(
            meta.is_file() && private_owner(&meta, uid),
            "expected a private socket lock file: {}",
            path.display()
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)?;
    let meta = lock.metadata()?;
    ensure!(
        meta.is_file() && private_owner(&meta, uid),
        "expected a private socket lock file"
    );
    lock.try_lock()
        .context("another shared MCP server holds the socket lock")?;
    Ok(lock)
}

struct ServerSocket {
    listener: UnixListener,
    path: PathBuf,
    dev: u64,
    inode: u64,
    _lock: File,
}

impl ServerSocket {
    async fn bind(path: &Path, uid: u32) -> Result<Self> {
        let path = private_socket_path(path, uid, true)?;
        let lock = socket_lock(&path, uid)?;
        if socket_metadata(&path, uid)?.is_some() {
            match tokio::time::timeout(Duration::from_secs(1), UnixStream::connect(&path)).await {
                Ok(Ok(_)) => bail!("another server is listening at {}", path.display()),
                Ok(Err(error))
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    fs::remove_file(&path)?;
                }
                Ok(Err(error)) => return Err(error).context("check existing Unix socket"),
                Err(error) => return Err(error).context("timed out checking existing Unix socket"),
            }
        }
        let listener = UnixListener::bind(&path).context("bind shared MCP Unix socket")?;
        let meta = fs::symlink_metadata(&path)?;
        let server = Self {
            listener,
            path,
            dev: meta.dev(),
            inode: meta.ino(),
            _lock: lock,
        };
        fs::set_permissions(&server.path, fs::Permissions::from_mode(0o600))?;
        Ok(server)
    }
}

impl Drop for ServerSocket {
    fn drop(&mut self) {
        // Keep the lock file itself, so subsequent processes cannot acquire a
        // different lock inode. Never unlink an unrelated replacement socket.
        if fs::symlink_metadata(&self.path).is_ok_and(|meta| {
            meta.file_type().is_socket() && meta.dev() == self.dev && meta.ino() == self.inode
        }) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

// An optional initial notification carries the local proxy's working directory.
// Older hosts ignore unknown notifications, and older proxies still use the
// host's original default. There is no new public MCP tool or network listener.
const CLIENT_CONTEXT: &str = "notifications/chaos/client_context";

#[async_trait::async_trait]
pub(super) trait ContextRunner: Send + Sync {
    async fn call_from(&self, name: &str, args: &Value, cwd: Option<&Path>) -> Result<Value>;
}

#[async_trait::async_trait]
impl ContextRunner for Services {
    async fn call_from(&self, name: &str, args: &Value, cwd: Option<&Path>) -> Result<Value> {
        self.call_tool_from(name, args, cwd).await
    }
}

#[async_trait::async_trait]
impl ContextRunner for super::routes::RoutedServices {
    async fn call_from(&self, name: &str, args: &Value, cwd: Option<&Path>) -> Result<Value> {
        self.call_from(name, args, cwd).await
    }
}

struct ClientRunner<'a> {
    services: &'a dyn ContextRunner,
    cwd: Option<PathBuf>,
}

#[async_trait::async_trait]
impl mcp::ToolRunner for ClientRunner<'_> {
    async fn call(&self, name: &str, args: Value) -> Result<Value> {
        let bare = name.strip_prefix("chaos_").unwrap_or(name);
        self.services
            .call_from(bare, &args, self.cwd.as_deref())
            .await
    }
}

async fn client(services: &dyn ContextRunner, stream: UnixStream) -> Result<()> {
    let (read, mut write) = stream.into_split();
    let mut reader = AsyncBufReader::new(read);
    let mut line = Vec::new();
    let mut runner = ClientRunner {
        services,
        cwd: None,
    };
    let mut first = true;
    while reader.read_until(b'\n', &mut line).await? != 0 {
        while matches!(line.last(), Some(b'\r' | b'\n')) {
            line.pop();
        }
        if !line.is_empty() {
            let response = match serde_json::from_slice::<Value>(&line) {
                Ok(request)
                    if first
                        && request.get("method").and_then(Value::as_str)
                            == Some(CLIENT_CONTEXT)
                        && request.get("id").is_none() =>
                {
                    let cwd = request
                        .pointer("/params/cwd")
                        .and_then(Value::as_str)
                        .context("shared MCP client omitted its working directory")?;
                    let cwd = Path::new(cwd);
                    ensure!(
                        cwd.is_absolute() && cwd.is_dir(),
                        "invalid shared MCP client working directory"
                    );
                    runner.cwd = Some(cwd.canonicalize()?);
                    None
                }
                Ok(request) => mcp::handle(&runner, &request).await,
                Err(error) => Some(mcp::json_error(
                    Value::Null,
                    -32700,
                    &format!("parse error: {error}"),
                )),
            };
            first = false;
            if let Some(response) = response {
                write.write_all(&serde_json::to_vec(&response)?).await?;
                write.write_all(b"\n").await?;
                write.flush().await?;
            }
        }
        line.clear();
    }
    Ok(())
}

pub(super) async fn serve(services: impl ContextRunner + 'static, path: &Path) -> Result<()> {
    let uid = current_uid()?;
    let socket = ServerSocket::bind(path, uid).await?;
    let services = Arc::new(services);
    tracing::info!(path = %socket.path.display(), "shared MCP server on private Unix socket");
    loop {
        let (stream, _) = socket.listener.accept().await?;
        match stream.peer_cred() {
            Ok(peer) if peer.uid() == uid => {
                let services = services.clone();
                tokio::spawn(async move {
                    if let Err(error) = client(services.as_ref(), stream).await {
                        tracing::debug!(%error, "shared MCP client disconnected");
                    }
                });
            }
            _ => tracing::warn!("rejected shared MCP connection without matching user credentials"),
        }
    }
}

/// Transparently tunnel newline-delimited stdio with half-close at input EOF.
/// Use a regular thread for stdin so server shutdown can still terminate this
/// process when the MCP host has left stdin open.
pub async fn proxy(path: &Path) -> Result<()> {
    let uid = current_uid()?;
    let path = private_socket_path(path, uid, false)?;
    ensure!(
        socket_metadata(&path, uid)?.is_some(),
        "shared MCP socket is missing: {}",
        path.display()
    );
    let stream = UnixStream::connect(&path)
        .await
        .context("connect to shared MCP server")?;
    ensure!(
        stream.peer_cred()?.uid() == uid,
        "shared MCP server has different user credentials"
    );
    let stream = stream.into_std()?;
    stream.set_nonblocking(false)?;
    let mut writer = stream.try_clone()?;
    let cwd = std::env::current_dir()?;
    let cwd = cwd
        .to_str()
        .context("shared MCP working directory must be UTF-8")?;
    let context = json!({"jsonrpc":"2.0", "method":CLIENT_CONTEXT, "params":{"cwd":cwd}});
    writeln!(writer, "{context}")?;
    writer.flush()?;
    let input_eof = Arc::new(AtomicBool::new(false));
    let flag = input_eof.clone();
    let input = thread::spawn(move || -> io::Result<()> {
        let result = io::copy(&mut io::stdin().lock(), &mut writer);
        if result.is_ok() {
            flag.store(true, Ordering::Release);
        }
        let shutdown = writer.shutdown(Shutdown::Write);
        result?;
        shutdown
    });
    let mut reader = BufReader::new(stream);
    let mut stdout = io::stdout().lock();
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line)? != 0 {
        stdout.write_all(&line)?;
        stdout.flush()?;
        line.clear();
    }
    ensure!(
        input_eof.load(Ordering::Acquire) || input.is_finished(),
        "shared MCP server closed the connection"
    );
    input
        .join()
        .map_err(|_| anyhow::anyhow!("MCP proxy input thread panicked"))??;
    Ok(())
}
