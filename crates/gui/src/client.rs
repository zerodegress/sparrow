//! Thin HTTP/SSE client for the Sparrow Management API plus local daemon
//! auto-start / attach supervisor. Kept 100% free of GPUI types so it can be
//! tested cleanly in headless environments.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionMode {
    Local,
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonAttachState {
    AlreadyRunning,
    StartedByGui,
}

#[derive(Debug, Clone)]
pub struct LocalConfigHint {
    pub config_path: Option<PathBuf>,
    pub base_url: String,
    pub admin_token: String,
}

impl LocalConfigHint {
    pub fn default_config_path() -> PathBuf {
        if let Ok(p) = std::env::var("SPARROW_CONFIG") {
            return PathBuf::from(p);
        }
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("sparrow").join("config.toml")
    }

    pub fn load() -> Self {
        let path = Self::default_config_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text, Some(path)),
            Err(_) => Self {
                config_path: Some(path),
                base_url: "http://127.0.0.1:8787".into(),
                admin_token: String::new(),
            },
        }
    }

    pub fn parse(toml_text: &str, config_path: Option<PathBuf>) -> Self {
        let val: toml::Value = toml::from_str(toml_text).unwrap_or(toml::Value::Table(Default::default()));
        let server = val.get("server");
        let listen = server
            .and_then(|s| s.get("listen"))
            .and_then(toml::Value::as_str)
            .unwrap_or("127.0.0.1:8787");
        let token = server
            .and_then(|s| s.get("admin_token"))
            .and_then(toml::Value::as_str)
            .unwrap_or("")
            .to_string();
        let host_port = listen.replace("0.0.0.0", "127.0.0.1");
        let base_url = if host_port.starts_with("http://") || host_port.starts_with("https://") {
            host_port
        } else {
            format!("http://{host_port}")
        };
        Self { config_path, base_url, admin_token: token }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StatusInfo {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub uptime_secs: u64,
    #[serde(default)]
    pub listen: String,
    #[serde(default)]
    pub uds_path: Option<String>,
    #[serde(default)]
    pub config_path: Option<String>,
    #[serde(default)]
    pub providers: usize,
    #[serde(default)]
    pub groups: usize,
    #[serde(default)]
    pub plugins: usize,
    #[serde(default)]
    pub sidecar_running: bool,
    #[serde(default)]
    pub requests_total: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountConfigItem {
    pub id: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub weight: u32,
    #[serde(default)]
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProviderItem {
    pub id: String,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub plugin: Option<String>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub account_strategy: String,
    #[serde(default)]
    pub cooldown_secs: u64,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub accounts: Vec<AccountConfigItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountRuntimeItem {
    pub provider: String,
    pub account: String,
    pub status: String,
    #[serde(default)]
    pub cooldown_remaining_secs: u64,
    #[serde(default)]
    pub requests: u64,
    #[serde(default)]
    pub failures: u64,
    #[serde(default)]
    pub in_flight: u32,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GroupMemberItem {
    pub provider: String,
    pub model: String,
    #[serde(default = "default_weight")]
    pub weight: u32,
}

fn default_weight() -> u32 {
    1
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GroupItem {
    pub id: String,
    #[serde(default)]
    pub strategy: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub members: Vec<GroupMemberItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RouteCandidate {
    pub provider: String,
    pub account: String,
    pub model: String,
    pub protocol: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginItem {
    pub id: String,
    pub path: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub hooks: Vec<String>,
    #[serde(default)]
    pub strategies: Vec<String>,
    #[serde(default)]
    pub agents: Vec<String>,
    #[serde(default)]
    pub calls: u64,
    #[serde(default)]
    pub avg_micros: f64,
    #[serde(default)]
    pub failures: u64,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StrategyItem {
    pub id: String,
    pub name: String,
    pub plugin: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SidecarAccountItem {
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub expired: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SidecarProviderItem {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub accounts: Vec<SidecarAccountItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SidecarInfo {
    #[serde(default)]
    pub configured_plugins: Vec<String>,
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub transport: String,
    #[serde(default)]
    pub cached_providers: Vec<SidecarProviderItem>,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WiringItem {
    pub agent: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub glyph: Option<String>,
    #[serde(default)]
    pub plugin: Option<String>,
    pub config_path: String,
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub gateway_url: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub drift_reasons: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TestResult {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub status: u16,
    #[serde(default)]
    pub latency_ms: u64,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub account: String,
    #[serde(default)]
    pub upstream_model: String,
    #[serde(default)]
    pub preview: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RequestEvent {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub account: String,
    #[serde(default)]
    pub upstream_model: String,
    #[serde(default)]
    pub status: u16,
    #[serde(default)]
    pub ms: u64,
    #[serde(default)]
    pub failed_before: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DashboardSnapshot {
    pub status: StatusInfo,
    pub providers: Vec<ProviderItem>,
    pub accounts: Vec<AccountRuntimeItem>,
    pub groups: Vec<GroupItem>,
    pub plugins: Vec<PluginItem>,
    pub strategies: Vec<StrategyItem>,
    pub sidecar: SidecarInfo,
    pub wiring: Vec<WiringItem>,
    pub models: Vec<String>,
}

#[derive(Clone)]
pub struct DaemonClient {
    http: reqwest::Client,
    pub base_url: String,
    pub token: String,
}

impl DaemonClient {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_default();
        Self {
            http,
            base_url: base_url.into().trim().trim_end_matches('/').to_string(),
            token: token.into().trim().to_string(),
        }
    }

    pub async fn healthz(&self) -> bool {
        let url = format!("{}/healthz", self.base_url);
        matches!(
            self.http.get(url).timeout(Duration::from_secs(2)).send().await,
            Ok(resp) if resp.status().is_success()
        )
    }

    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value> {
        let url = format!("{}/api/v1{path}", self.base_url);
        let mut req = self.http.request(method, &url);
        if !self.token.is_empty() {
            req = req.bearer_auth(&self.token);
        }
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp = req.send().await.with_context(|| format!("request failed: {url}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !status.is_success() {
            let msg = val.get("error").and_then(Value::as_str).unwrap_or(&text);
            bail!("{status}: {msg}");
        }
        Ok(val)
    }

    async fn get_typed<T: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<T> {
        let v = self.call(reqwest::Method::GET, path, None).await?;
        serde_json::from_value(v).with_context(|| format!("decoding {path}"))
    }

    pub async fn fetch_snapshot(&self) -> Result<DashboardSnapshot> {
        let (status, providers, accounts, groups, plugins, strategies, sidecar, wiring, models) = tokio::try_join!(
            self.get_typed("/status"),
            self.get_typed("/providers"),
            self.get_typed("/accounts"),
            self.get_typed("/groups"),
            self.get_typed("/plugins"),
            self.get_typed("/strategies"),
            self.get_typed("/sidecar"),
            self.get_typed("/wiring"),
            self.get_typed("/models"),
        )?;
        Ok(DashboardSnapshot { status, providers, accounts, groups, plugins, strategies, sidecar, wiring, models })
    }

    pub async fn reload_config(&self) -> Result<()> {
        let _ = self.call(reqwest::Method::POST, "/config/reload", None).await?;
        Ok(())
    }

    pub async fn create_provider(&self, id: &str, protocol: &str, base_url: &str, models: Vec<String>, api_key: &str, strategy: &str) -> Result<()> {
        let body = json!({
            "id": id,
            "protocol": protocol,
            "base_url": base_url,
            "models": models,
            "account_strategy": strategy,
            "cooldown_secs": 60,
            "enabled": true,
            "accounts": [{ "id": "main", "api_key": api_key, "weight": 1, "enabled": true }]
        });
        let _ = self.call(reqwest::Method::POST, "/providers", Some(body)).await?;
        Ok(())
    }

    pub async fn update_provider(&self, id: &str, provider: &ProviderItem) -> Result<()> {
        let body = serde_json::to_value(provider)?;
        let _ = self.call(reqwest::Method::PUT, &format!("/providers/{id}"), Some(body)).await?;
        Ok(())
    }

    pub async fn delete_provider(&self, id: &str) -> Result<()> {
        let _ = self.call(reqwest::Method::DELETE, &format!("/providers/{id}"), None).await?;
        Ok(())
    }

    pub async fn reset_account(&self, provider: &str, account: &str) -> Result<()> {
        let _ = self.call(reqwest::Method::POST, &format!("/accounts/{provider}/{account}/reset"), None).await?;
        Ok(())
    }

    pub async fn create_group(&self, id: &str, strategy: &str, members: Vec<GroupMemberItem>) -> Result<()> {
        let body = json!({ "id": id, "strategy": strategy, "enabled": true, "members": members });
        let _ = self.call(reqwest::Method::POST, "/groups", Some(body)).await?;
        Ok(())
    }

    pub async fn update_group(&self, id: &str, group: &GroupItem) -> Result<()> {
        let body = serde_json::to_value(group)?;
        let _ = self.call(reqwest::Method::PUT, &format!("/groups/{id}"), Some(body)).await?;
        Ok(())
    }

    pub async fn delete_group(&self, id: &str) -> Result<()> {
        let _ = self.call(reqwest::Method::DELETE, &format!("/groups/{id}"), None).await?;
        Ok(())
    }

    pub async fn route_preview(&self, model: &str) -> Result<Vec<RouteCandidate>> {
        self.get_typed(&format!("/route/{model}")).await
    }

    pub async fn create_plugin(&self, id: &str, path: &str, kind: &str) -> Result<()> {
        let body = json!({ "id": id, "path": path, "kind": kind, "enabled": true });
        let _ = self.call(reqwest::Method::POST, "/plugins", Some(body)).await?;
        Ok(())
    }

    pub async fn set_plugin_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        let cfg = self.call(reqwest::Method::GET, "/config", None).await?;
        let Some(mut entry) = cfg["plugins"].as_array().and_then(|a| a.iter().find(|x| x["id"] == id)).cloned() else {
            bail!("plugin {id} not found");
        };
        entry["enabled"] = json!(enabled);
        let _ = self.call(reqwest::Method::PUT, &format!("/plugins/{id}"), Some(entry)).await?;
        Ok(())
    }

    pub async fn delete_plugin(&self, id: &str) -> Result<()> {
        let _ = self.call(reqwest::Method::DELETE, &format!("/plugins/{id}"), None).await?;
        Ok(())
    }

    pub async fn sidecar_providers(&self, sync: bool) -> Result<Vec<SidecarProviderItem>> {
        let v = self.call(reqwest::Method::POST, "/sidecar/providers", Some(json!({ "sync": sync }))).await?;
        let items: Vec<SidecarProviderItem> = serde_json::from_value(v.get("providers").cloned().unwrap_or_else(|| json!([])))?;
        Ok(items)
    }

    pub async fn sidecar_set_apikey(&self, provider: &str, account: &str, key: &str) -> Result<()> {
        let _ = self
            .call(reqwest::Method::POST, "/sidecar/auth/apikey", Some(json!({ "provider": provider, "account": account, "key": key })))
            .await?;
        Ok(())
    }

    pub async fn connect_wiring(&self, agent: &str, gateway_url: Option<String>, model: Option<String>) -> Result<()> {
        let body = json!({ "gateway_url": gateway_url, "model": model });
        let _ = self.call(reqwest::Method::POST, &format!("/wiring/{agent}/connect"), Some(body)).await?;
        Ok(())
    }

    pub async fn disconnect_wiring(&self, agent: &str) -> Result<()> {
        let _ = self.call(reqwest::Method::POST, &format!("/wiring/{agent}/disconnect"), None).await?;
        Ok(())
    }

    pub async fn test_connectivity(&self, model: &str, prompt: &str) -> Result<TestResult> {
        let v = self.call(reqwest::Method::POST, "/test", Some(json!({ "model": model, "prompt": prompt }))).await?;
        Ok(serde_json::from_value(v)?)
    }

    pub fn spawn_event_stream(&self, tx: mpsc::UnboundedSender<RequestEvent>) -> tokio::task::JoinHandle<()> {
        let client = self.clone();
        tokio::spawn(async move {
            let url = format!("{}/api/v1/events", client.base_url);
            let mut req = client.http.get(&url);
            if !client.token.is_empty() {
                req = req.bearer_auth(&client.token);
            }
            let Ok(resp) = req.send().await else { return };
            if !resp.status().is_success() {
                return;
            }
            let mut stream = resp.bytes_stream();
            let mut buf = String::new();
            while let Some(Ok(chunk)) = stream.next().await {
                buf.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(idx) = buf.find("\n\n") {
                    let frame = buf[..idx].to_string();
                    buf = buf[idx + 2..].to_string();
                    for line in frame.lines() {
                        if let Some(data) = line.strip_prefix("data:")
                            && let Ok(ev) = serde_json::from_str::<RequestEvent>(data.trim())
                            && tx.send(ev).is_err()
                        {
                            return;
                        }
                    }
                }
            }
        })
    }
}

/// Manages an optional local `sparrow serve` child process started by the GUI.
/// Never kills an externally started daemon.
#[derive(Default)]
pub struct LocalDaemonSupervisor {
    child: Mutex<Option<Child>>,
}

impl LocalDaemonSupervisor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_managed(&self) -> bool {
        self.child.lock().ok().is_some_and(|g| g.is_some())
    }

    fn locate_sparrow_bin() -> PathBuf {
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let sibling = dir.join("sparrow");
            if sibling.is_file() {
                return sibling;
            }
        }
        PathBuf::from("sparrow")
    }

    pub async fn ensure_running(&self, client: &DaemonClient, config_path: Option<&Path>) -> Result<DaemonAttachState> {
        if client.healthz().await {
            return Ok(DaemonAttachState::AlreadyRunning);
        }
        let bin = Self::locate_sparrow_bin();
        let mut cmd = Command::new(&bin);
        if let Some(p) = config_path {
            cmd.arg("--config").arg(p);
        }
        cmd.arg("serve").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let child = cmd.spawn().with_context(|| format!("failed to launch local daemon `{}`", bin.display()))?;
        if let Ok(mut g) = self.child.lock() {
            *g = Some(child);
        }
        for _ in 0..50 {
            if client.healthz().await {
                return Ok(DaemonAttachState::StartedByGui);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.stop();
        bail!("started `{}` but daemon did not become ready at {}", bin.display(), client.base_url);
    }

    pub fn stop(&self) {
        if let Ok(mut g) = self.child.lock()
            && let Some(mut c) = g.take()
        {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for LocalDaemonSupervisor {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn parses_local_config_hint() {
        let hint = LocalConfigHint::parse(
            r#"
[server]
listen = "0.0.0.0:9999"
admin_token = "sp-admin-xyz"
"#,
            None,
        );
        assert_eq!(hint.base_url, "http://127.0.0.1:9999");
        assert_eq!(hint.admin_token, "sp-admin-xyz");
    }

    #[tokio::test]
    async fn client_healthz_and_snapshot_against_mock() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/");
                    let body = match path {
                        "/healthz" => "ok",
                        "/api/v1/status" => r#"{"name":"sparrow","version":"0.1.0","uptime_secs":5,"providers":1,"groups":0,"plugins":0,"sidecar_running":false,"requests_total":3}"#,
                        "/api/v1/sidecar" => r#"{"configured_plugins":[],"running":false,"transport":"stdio","cached_providers":[]}"#,
                        _ => "[]",
                    };
                    let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        let client = DaemonClient::new(format!("http://{addr}"), "tok");
        assert!(client.healthz().await);
        let snap = client.fetch_snapshot().await.expect("snapshot");
        assert_eq!(snap.status.version, "0.1.0");
        assert_eq!(snap.status.requests_total, 3);
        assert!(!snap.sidecar.running);
    }
}
