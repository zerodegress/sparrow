//! Lazy Bun sidecar manager for Magpie / OpenCode v1 provider & auth plugins.
//!
//! Zero overhead invariant: Bun is NEVER spawned during `configure()` or
//! `status()`, and is immediately shut down when the last provider plugin is
//! disabled or removed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sparrow_core::PluginConfig;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, mpsc, oneshot};

#[derive(Debug, Clone)]
pub enum SidecarTransport {
    Stdio,
    #[cfg(unix)]
    Uds(PathBuf),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SidecarAuthMethod {
    pub index: usize,
    #[serde(rename = "type")]
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub prompts: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SidecarAccount {
    pub id: String,
    pub key: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub expired: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SidecarProvider {
    pub id: String,
    #[serde(default)]
    pub plugin_id: String,
    pub name: String,
    pub protocol: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub auth_methods: Vec<SidecarAuthMethod>,
    #[serde(default)]
    pub accounts: Vec<SidecarAccount>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SidecarStatus {
    pub configured_plugins: Vec<String>,
    pub running: bool,
    pub transport: &'static str,
    pub cached_providers: Vec<SidecarProvider>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SidecarFetchRequest {
    pub provider: String,
    pub account: String,
    pub model: String,
    pub url: String,
    pub method: String,
    pub headers: HashMap<String, String>,
    pub body: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct SidecarFetchHead {
    pub status: u16,
    pub headers: HashMap<String, String>,
}

enum Pending {
    Unary(oneshot::Sender<Result<Value, String>>),
    Fetch {
        head: Option<oneshot::Sender<Result<SidecarFetchHead, String>>>,
        chunks: mpsc::Sender<Result<Vec<u8>, String>>,
    },
}

struct LiveSidecar {
    child: Mutex<Child>,
    write_tx: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<u64, Pending>>>,
    next_id: AtomicU64,
    alive: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(unix)]
    cleanup_sock: Option<PathBuf>,
}

impl LiveSidecar {
    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    fn send_json(&self, msg: &Value) -> Result<(), String> {
        let line = serde_json::to_string(msg).map_err(|e| e.to_string())?;
        self.write_tx.send(format!("{line}\n")).map_err(|_| "sidecar transport closed".to_string())
    }

    async fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, Pending::Unary(tx));
        if let Err(e) = self.send_json(&json!({ "id": id, "method": method, "params": params })) {
            self.pending.lock().await.remove(&id);
            return Err(e);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err("sidecar exited before replying".into()),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(format!("sidecar RPC {method} timed out"))
            }
        }
    }

    async fn fetch(&self, req: SidecarFetchRequest, first_byte_timeout: Duration) -> Result<(SidecarFetchHead, mpsc::Receiver<Result<Vec<u8>, String>>), String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (head_tx, head_rx) = oneshot::channel();
        let (chunk_tx, chunk_rx) = mpsc::channel::<Result<Vec<u8>, String>>(64);
        self.pending.lock().await.insert(id, Pending::Fetch { head: Some(head_tx), chunks: chunk_tx });
        let params = serde_json::to_value(&req).map_err(|e| e.to_string())?;
        if let Err(e) = self.send_json(&json!({ "id": id, "method": "fetch", "params": params })) {
            self.pending.lock().await.remove(&id);
            return Err(e);
        }
        match tokio::time::timeout(first_byte_timeout, head_rx).await {
            Ok(Ok(Ok(head))) => Ok((head, chunk_rx)),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(_)) => Err("sidecar exited before returning response head".into()),
            Err(_) => {
                let _ = self.send_json(&json!({ "method": "abort", "params": { "id": id } }));
                self.pending.lock().await.remove(&id);
                Err("timeout waiting for sidecar response head".into())
            }
        }
    }

    async fn shutdown(&self) {
        self.alive.store(false, Ordering::Release);
        let mut child = self.child.lock().await;
        let _ = child.kill().await;
        let _ = child.wait().await;
        #[cfg(unix)]
        if let Some(sock) = &self.cleanup_sock {
            let _ = std::fs::remove_file(sock);
        }
    }
}

fn resolve_host_script(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = explicit
        && p.is_file()
    {
        return Ok(p.to_path_buf());
    }
    if let Ok(env_p) = std::env::var("SPARROW_BUN_HOST") {
        let p = PathBuf::from(env_p);
        if p.is_file() {
            return Ok(p);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for rel in ["sidecar/bun-host/host.js", "../share/sparrow/bun-host/host.js"] {
            let p = dir.join(rel);
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    for cand in [
        "/usr/local/share/sparrow/bun-host/host.js",
        "sidecar/bun-host/host.js",
        "../../sidecar/bun-host/host.js",
    ] {
        let p = PathBuf::from(cand);
        if p.is_file() {
            return Ok(p);
        }
    }
    Err("cannot locate sidecar/bun-host/host.js (set SPARROW_BUN_HOST)".into())
}

fn spawn_io_tasks<R, W>(
    reader: R,
    mut writer: W,
    pending: Arc<Mutex<HashMap<u64, Pending>>>,
    alive: Arc<std::sync::atomic::AtomicBool>,
) -> mpsc::UnboundedSender<String>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (write_tx, mut write_rx) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        while let Some(line) = write_rx.recv().await {
            if writer.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if writer.flush().await.is_err() {
                break;
            }
        }
    });

    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let id = v.get("id").and_then(Value::as_u64);
            let event = v.get("event").and_then(Value::as_str);

            if id.is_none() {
                if let Some(ev) = event {
                    match ev {
                        "log" => {
                            let lvl = v.get("level").and_then(Value::as_str).unwrap_or("info");
                            let msg = v.get("message").and_then(Value::as_str).unwrap_or("");
                            match lvl {
                                "error" => tracing::error!(sidecar = "bun", "{msg}"),
                                "warn" => tracing::warn!(sidecar = "bun", "{msg}"),
                                "debug" => tracing::debug!(sidecar = "bun", "{msg}"),
                                _ => tracing::info!(sidecar = "bun", "{msg}"),
                            }
                        }
                        "auth" => {
                            let prov = v.get("provider").and_then(Value::as_str).unwrap_or("");
                            let acct = v.get("account").and_then(Value::as_str).unwrap_or("");
                            tracing::info!(sidecar = "bun", provider = prov, account = acct, "plugin credential updated");
                        }
                        _ => {}
                    }
                }
                continue;
            }
            let Some(req_id) = id else { continue };

            if let Some(ev) = event {
                let mut map = pending.lock().await;
                if let Some(Pending::Fetch { head, chunks }) = map.get_mut(&req_id) {
                    match ev {
                        "head" => {
                            let status = v.get("status").and_then(Value::as_u64).unwrap_or(502) as u16;
                            let mut hdrs = HashMap::new();
                            if let Some(obj) = v.get("headers").and_then(Value::as_object) {
                                for (k, val) in obj {
                                    if let Some(s) = val.as_str() {
                                        hdrs.insert(k.to_ascii_lowercase(), s.to_string());
                                    }
                                }
                            }
                            if let Some(htx) = head.take() {
                                let _ = htx.send(Ok(SidecarFetchHead { status, headers: hdrs }));
                            }
                        }
                        "chunk" => {
                            if let Some(b64) = v.get("data").and_then(Value::as_str)
                                && let Ok(bytes) = BASE64.decode(b64)
                            {
                                let _ = chunks.send(Ok(bytes)).await;
                            }
                        }
                        _ => {}
                    }
                }
                continue;
            }

            // Final message for a call (`result` or `error`).
            let entry = pending.lock().await.remove(&req_id);
            let Some(item) = entry else { continue };
            let err_msg = v
                .get("error")
                .and_then(|e| e.get("message").and_then(Value::as_str).or_else(|| e.as_str()))
                .map(str::to_string);
            match item {
                Pending::Unary(tx) => {
                    if let Some(msg) = err_msg {
                        let _ = tx.send(Err(msg));
                    } else {
                        let _ = tx.send(Ok(v.get("result").cloned().unwrap_or(Value::Null)));
                    }
                }
                Pending::Fetch { head, chunks } => {
                    if let Some(msg) = err_msg {
                        if let Some(htx) = head {
                            let _ = htx.send(Err(msg));
                        } else {
                            let _ = chunks.send(Err(msg)).await;
                        }
                    } else if let Some(htx) = head {
                        let _ = htx.send(Err("sidecar fetch finished without response head".into()));
                    }
                }
            }
        }
        alive.store(false, Ordering::Release);
        let mut map = pending.lock().await;
        for (_, item) in map.drain() {
            match item {
                Pending::Unary(tx) => {
                    let _ = tx.send(Err("sidecar process exited".into()));
                }
                Pending::Fetch { head, chunks } => {
                    if let Some(htx) = head {
                        let _ = htx.send(Err("sidecar process exited".into()));
                    } else {
                        let _ = chunks.send(Err("sidecar process exited".into())).await;
                    }
                }
            }
        }
    });

    write_tx
}

pub struct SidecarManager {
    config_dir: Option<PathBuf>,
    host_script: Option<PathBuf>,
    bun_bin: String,
    transport: SidecarTransport,
    configured: RwLock<Vec<PluginConfig>>,
    cached_providers: RwLock<Vec<SidecarProvider>>,
    last_error: RwLock<Option<String>>,
    live: Mutex<Option<Arc<LiveSidecar>>>,
}

impl SidecarManager {
    pub fn new(config_dir: Option<PathBuf>) -> Self {
        let bun_bin = std::env::var("SPARROW_BUN").unwrap_or_else(|_| "bun".into());
        Self::with_options(config_dir, None, bun_bin, SidecarTransport::Stdio)
    }

    pub fn with_options(
        config_dir: Option<PathBuf>,
        host_script: Option<PathBuf>,
        bun_bin: String,
        transport: SidecarTransport,
    ) -> Self {
        Self {
            config_dir,
            host_script,
            bun_bin,
            transport,
            configured: RwLock::new(Vec::new()),
            cached_providers: RwLock::new(Vec::new()),
            last_error: RwLock::new(None),
            live: Mutex::new(None),
        }
    }

    /// Update the configured OpenCode provider plugins. NEVER spawns Bun.
    /// If the plugin list is now empty, shuts down any running sidecar immediately.
    pub fn configure(&self, plugins: Vec<PluginConfig>) {
        let empty = plugins.is_empty();
        if let Ok(mut g) = self.configured.write() {
            *g = plugins;
        }
        if empty {
            if let Ok(mut c) = self.cached_providers.write() {
                c.clear();
            }
            if let Ok(mut live) = self.live.try_lock()
                && let Some(proc) = live.take()
            {
                tokio::spawn(async move { proc.shutdown().await });
            }
        } else if let Ok(mut live) = self.live.try_lock()
            && let Some(proc) = live.take()
        {
            // Next call will lazily restart with the updated plugin list.
            tokio::spawn(async move { proc.shutdown().await });
        }
    }

    pub fn is_running(&self) -> bool {
        self.live.try_lock().ok().and_then(|g| g.clone()).is_some_and(|p| p.is_alive())
    }

    pub fn status(&self) -> SidecarStatus {
        let configured_plugins = self.configured.read().ok().map(|g| g.iter().map(|p| p.id.clone()).collect()).unwrap_or_default();
        let cached_providers = self.cached_providers.read().ok().map(|g| g.clone()).unwrap_or_default();
        let last_error = self.last_error.read().ok().and_then(|g| g.clone());
        let transport = match &self.transport {
            SidecarTransport::Stdio => "stdio",
            #[cfg(unix)]
            SidecarTransport::Uds(_) => "uds",
        };
        SidecarStatus {
            configured_plugins,
            running: self.is_running(),
            transport,
            cached_providers,
            last_error,
        }
    }

    fn set_last_error(&self, err: Option<String>) {
        if let Ok(mut g) = self.last_error.write() {
            *g = err;
        }
    }

    async fn ensure_started(&self) -> Result<Arc<LiveSidecar>, String> {
        let plugins = self.configured.read().ok().map(|g| g.clone()).unwrap_or_default();
        if plugins.is_empty() {
            return Err("no OpenCode provider plugins configured".into());
        }
        let mut guard = self.live.lock().await;
        if let Some(existing) = guard.as_ref()
            && existing.is_alive()
        {
            return Ok(existing.clone());
        }
        let script = resolve_host_script(self.host_script.as_deref()).inspect_err(|e| self.set_last_error(Some(e.clone())))?;
        let pending = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));

        let (child, write_tx, cleanup_sock) = match &self.transport {
            SidecarTransport::Stdio => {
                let mut child = Command::new(&self.bun_bin)
                    .arg(&script)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| format!("failed to spawn {} {}: {e}", self.bun_bin, script.display()))
                    .inspect_err(|e| self.set_last_error(Some(e.clone())))?;
                let stdin = child.stdin.take().ok_or_else(|| "failed to open sidecar stdin".to_string())?;
                let stdout = child.stdout.take().ok_or_else(|| "failed to open sidecar stdout".to_string())?;
                let tx = spawn_io_tasks(stdout, stdin, pending.clone(), alive.clone());
                (child, tx, None)
            }
            #[cfg(unix)]
            SidecarTransport::Uds(sock_path) => {
                let _ = std::fs::remove_file(sock_path);
                let child = Command::new(&self.bun_bin)
                    .arg(&script)
                    .arg("--socket")
                    .arg(sock_path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| format!("failed to spawn {} {}: {e}", self.bun_bin, script.display()))
                    .inspect_err(|e| self.set_last_error(Some(e.clone())))?;
                let mut connected = None;
                for _ in 0..50 {
                    if let Ok(stream) = UnixStream::connect(sock_path).await {
                        connected = Some(stream);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                let Some(stream) = connected else {
                    let mut c = child;
                    let _ = c.kill().await;
                    let msg = format!("timed out connecting to sidecar socket {}", sock_path.display());
                    self.set_last_error(Some(msg.clone()));
                    return Err(msg);
                };
                let (reader, writer) = stream.into_split();
                let tx = spawn_io_tasks(reader, writer, pending.clone(), alive.clone());
                (child, tx, Some(sock_path.clone()))
            }
        };

        let live = Arc::new(LiveSidecar {
            child: Mutex::new(child),
            write_tx,
            pending,
            next_id: AtomicU64::new(1),
            alive,
            #[cfg(unix)]
            cleanup_sock,
        });

        let data_dir = self.config_dir.clone().unwrap_or_else(|| PathBuf::from("."));
        let auth_file = data_dir.join("plugin-auth.json");
        let init_plugins: Vec<Value> = plugins
            .iter()
            .map(|p| {
                json!({
                    "id": p.id,
                    "path": p.path,
                    "options": p.options,
                })
            })
            .collect();
        let init_res = live
            .call(
                "init",
                json!({
                    "plugins": init_plugins,
                    "dataDir": data_dir.display().to_string(),
                    "authFile": auth_file.display().to_string(),
                }),
                Duration::from_secs(20),
            )
            .await;
        if let Err(e) = init_res {
            live.shutdown().await;
            self.set_last_error(Some(e.clone()));
            return Err(e);
        }
        self.set_last_error(None);
        *guard = Some(live.clone());
        Ok(live)
    }

    pub async fn ping(&self) -> Result<Value, String> {
        self.ensure_started().await?.call("ping", json!({}), Duration::from_secs(5)).await
    }

    pub async fn list_providers(&self) -> Result<Vec<SidecarProvider>, String> {
        let res = self.ensure_started().await?.call("provider.list", json!({}), Duration::from_secs(15)).await?;
        let providers: Vec<SidecarProvider> = serde_json::from_value(res.get("providers").cloned().unwrap_or_else(|| json!([])))
            .map_err(|e| format!("invalid provider.list reply: {e}"))?;
        if let Ok(mut g) = self.cached_providers.write() {
            *g = providers.clone();
        }
        Ok(providers)
    }

    pub async fn set_api_key(&self, provider: &str, account: &str, key: &str) -> Result<Value, String> {
        self.ensure_started()
            .await?
            .call("auth.setApiKey", json!({ "provider": provider, "account": account, "key": key }), Duration::from_secs(10))
            .await
    }

    pub async fn authorize(&self, provider: &str, method: usize, account: &str, inputs: Value) -> Result<Value, String> {
        self.ensure_started()
            .await?
            .call(
                "auth.authorize",
                json!({ "provider": provider, "method": method, "account": account, "inputs": inputs }),
                Duration::from_secs(30),
            )
            .await
    }

    pub async fn callback(&self, session: &str, code: &str) -> Result<Value, String> {
        self.ensure_started()
            .await?
            .call("auth.callback", json!({ "session": session, "code": code }), Duration::from_secs(30))
            .await
    }

    pub async fn remove_auth(&self, provider: &str, account: &str) -> Result<Value, String> {
        self.ensure_started()
            .await?
            .call("auth.remove", json!({ "provider": provider, "account": account }), Duration::from_secs(10))
            .await
    }

    pub async fn fetch(
        &self,
        req: SidecarFetchRequest,
        first_byte_timeout: Duration,
    ) -> Result<(SidecarFetchHead, mpsc::Receiver<Result<Vec<u8>, String>>), String> {
        self.ensure_started().await?.fetch(req, first_byte_timeout).await
    }

    pub async fn shutdown(&self) {
        if let Some(proc) = self.live.lock().await.take() {
            proc.shutdown().await;
        }
    }
}
