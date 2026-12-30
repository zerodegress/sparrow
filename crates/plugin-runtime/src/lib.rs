//! Magpie-compatible JS gateway middleware and custom routing strategy runtime
//! powered by pooled QuickJS-NG (`rquickjs`) workers.

pub mod account_ref;
pub mod bigint;
pub mod discovery;
pub mod sidecar;
mod worker;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sparrow_core::PluginConfig;
use sparrow_core::router::{Seat, StrategyResolver};
use sparrow_wiring::{CustomAgentHooks, CustomAgentSpec};

use crate::discovery::DiscoveredPlugin;
pub use crate::sidecar::{SidecarFetchHead, SidecarFetchRequest, SidecarManager, SidecarProvider, SidecarStatus, SidecarTransport};
use crate::worker::{HookOutcome, WorkerCapabilities, WorkerHandle};

const MAX_IDLE_WORKERS_PER_PLUGIN: usize = 8;
const USAGE_QUEUE_CAPACITY: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HookKind {
    OnRequest,
    OnAccount,
    OnProvider,
    OnEvent,
    OnResponse,
}

impl HookKind {
    pub fn as_str(self) -> &'static str {
        match self {
            HookKind::OnRequest => "onRequest",
            HookKind::OnAccount => "onAccount",
            HookKind::OnProvider => "onProvider",
            HookKind::OnEvent => "onEvent",
            HookKind::OnResponse => "onResponse",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct HookTimeouts {
    pub request: Duration,
    pub response: Duration,
    pub event: Duration,
    pub load: Duration,
    pub strategy: Duration,
    pub usage: Duration,
}

impl Default for HookTimeouts {
    fn default() -> Self {
        Self {
            request: Duration::from_secs(15),
            response: Duration::from_secs(5),
            event: Duration::from_secs(1),
            load: Duration::from_secs(15),
            strategy: Duration::from_secs(5),
            usage: Duration::from_secs(1),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestInfo {
    pub protocol: String,
    pub model: String,
    pub stream: bool,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderHookInfo {
    pub id: String,
    pub name: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AccountHookInfo {
    pub provider: String,
    pub account_id: String,
    pub name: String,
    pub kind: String,
    pub model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRow {
    pub time: i64,
    pub agent: String,
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_account: Option<String>,
    pub model: String,
    pub ms: u64,
    pub status: u16,
    #[serde(default)]
    pub rejected: bool,
    #[serde(default)]
    pub tries: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reject {
    pub status: u16,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventAction {
    Keep,
    Replace(Vec<u8>),
    Drop,
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginStatus {
    pub id: String,
    pub path: String,
    pub kind: String,
    pub enabled: bool,
    pub hooks: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub events: Option<Vec<String>>,
    pub strategies: Vec<String>,
    #[serde(default)]
    pub agents: Vec<String>,
    pub usage: bool,
    pub calls: u64,
    pub avg_micros: f64,
    pub failures: u64,
    pub orders: u64,
    pub rows: u64,
    pub dropped: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StrategyInfo {
    pub id: String,
    pub name: String,
    pub plugin: String,
}

struct Stats {
    calls: AtomicU64,
    nanos: AtomicU64,
    failures: AtomicU64,
    orders: AtomicU64,
    rows: AtomicU64,
    dropped: AtomicU64,
    last_error: RwLock<Option<String>>,
}

impl Stats {
    fn new() -> Self {
        Self {
            calls: AtomicU64::new(0),
            nanos: AtomicU64::new(0),
            failures: AtomicU64::new(0),
            orders: AtomicU64::new(0),
            rows: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            last_error: RwLock::new(None),
        }
    }
    fn record_call(&self, elapsed: Duration) {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.nanos.fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
    }
    fn record_failure(&self, plugin_id: &str, hook: &str, msg: &str) {
        self.failures.fetch_add(1, Ordering::Relaxed);
        let full = format!("{hook}: {msg}");
        if let Ok(mut g) = self.last_error.write() {
            *g = Some(full.clone());
        }
        tracing::warn!(plugin = %plugin_id, "{full}");
    }
}

struct LoadedPlugin {
    cfg: PluginConfig,
    discovered: DiscoveredPlugin,
    caps: WorkerCapabilities,
    events_filter: Option<HashSet<String>>,
    strategy_ids: Vec<String>,
    pool: Mutex<Vec<WorkerHandle>>,
    points: Option<Arc<WorkerHandle>>,
    usage_tx: Option<mpsc::SyncSender<String>>,
    stats: Arc<Stats>,
    load_limit: Duration,
    usage_limit: Duration,
}

impl LoadedPlugin {
    fn has_hook(&self, hook: HookKind) -> bool {
        self.caps.hooks.contains(&hook)
    }

    fn wants_event(&self, name: &str) -> bool {
        match &self.events_filter {
            None => true,
            Some(set) => set.contains(name),
        }
    }

    fn checkout(&self) -> Result<WorkerHandle, String> {
        if let Ok(mut g) = self.pool.lock()
            && let Some(h) = g.pop()
        {
            return Ok(h);
        }
        WorkerHandle::spawn(self.discovered.clone(), self.load_limit)
    }

    fn checkin(&self, handle: WorkerHandle) {
        handle.end_request();
        if let Ok(mut g) = self.pool.lock()
            && g.len() < MAX_IDLE_WORKERS_PER_PLUGIN
        {
            g.push(handle);
        }
    }

    fn routing_id(&self, strat_name: &str) -> String {
        format!("{}/{}", self.discovered.short_name, strat_name)
    }
}

struct Snapshot {
    loaded: Vec<Arc<LoadedPlugin>>,
    provider_plugins: Vec<PluginConfig>,
    errors: Vec<(PluginConfig, String)>,
    disabled: Vec<PluginConfig>,
    strategies: HashMap<String, (Arc<LoadedPlugin>, String)>,
    agents: HashMap<String, (Arc<LoadedPlugin>, CustomAgentSpec)>,
    has_request_hooks: bool,
    has_event_hooks: bool,
    has_response_hooks: bool,
}

pub struct PluginManager {
    ref_key: Vec<u8>,
    timeouts: HookTimeouts,
    snapshot: RwLock<Arc<Snapshot>>,
    pub sidecar: Arc<SidecarManager>,
}

impl PluginManager {
    pub fn new(config_dir: Option<PathBuf>) -> Self {
        Self::with_timeouts(config_dir, HookTimeouts::default())
    }

    pub fn with_timeouts(config_dir: Option<PathBuf>, timeouts: HookTimeouts) -> Self {
        let ref_key = account_ref::load_or_create_key(config_dir.as_deref());
        let sidecar = Arc::new(SidecarManager::new(config_dir));
        let empty = Arc::new(Snapshot {
            loaded: Vec::new(),
            provider_plugins: Vec::new(),
            errors: Vec::new(),
            disabled: Vec::new(),
            strategies: HashMap::new(),
            agents: HashMap::new(),
            has_request_hooks: false,
            has_event_hooks: false,
            has_response_hooks: false,
        });
        Self { ref_key, timeouts, snapshot: RwLock::new(empty), sidecar }
    }

    /// Recompile and swap in the active middleware set from `plugins`, and
    /// register OpenCode provider plugins lazily with the Bun sidecar (never
    /// spawning Bun during reload).
    pub fn reload(&self, plugins: &[PluginConfig]) {
        let mut loaded = Vec::new();
        let mut provider_plugins = Vec::new();
        let mut errors = Vec::new();
        let mut disabled = Vec::new();
        let mut strategies = HashMap::new();
        let mut agents: HashMap<String, (Arc<LoadedPlugin>, CustomAgentSpec)> = HashMap::new();
        let mut has_request_hooks = false;
        let mut has_event_hooks = false;
        let mut has_response_hooks = false;

        for cfg in plugins {
            if !cfg.enabled {
                disabled.push(cfg.clone());
                continue;
            }
            let cap_kind = discovery::classify(cfg);
            if cap_kind.has_provider() {
                provider_plugins.push(cfg.clone());
            }
            if !cap_kind.has_middleware() {
                continue;
            }
            let discovered = match discovery::discover(cfg) {
                Ok(d) => d,
                Err(e) => {
                    tracing::error!(plugin = %cfg.id, error = %e, "failed to discover plugin");
                    errors.push((cfg.clone(), e));
                    continue;
                }
            };
            let first = match WorkerHandle::spawn(discovered.clone(), self.timeouts.load) {
                Ok(h) => h,
                Err(e) => {
                    tracing::error!(plugin = %cfg.id, error = %e, "failed to load plugin");
                    errors.push((cfg.clone(), e));
                    continue;
                }
            };
            let caps = first.caps.clone();
            let stats = Arc::new(Stats::new());

            let (points, usage_tx) = if !caps.strategies.is_empty() || !caps.agents.is_empty() || caps.has_usage {
                match WorkerHandle::spawn(discovered.clone(), self.timeouts.load) {
                    Ok(pt) => {
                        let pt = Arc::new(pt);
                        let utx = if caps.has_usage {
                            let (tx, rx) = mpsc::sync_channel::<String>(USAGE_QUEUE_CAPACITY);
                            let pt_bg = pt.clone();
                            let opts = discovered.options_json.clone();
                            let lim = self.timeouts.usage;
                            let st = stats.clone();
                            let pid = cfg.id.clone();
                            let _ = thread::Builder::new().name(format!("sparrow-use-{}", discovered.short_name)).spawn(move || {
                                while let Ok(row_json) = rx.recv() {
                                    let res = pt_bg.call_usage(row_json, opts.clone(), lim);
                                    st.rows.fetch_add(1, Ordering::Relaxed);
                                    if let Err(e) = res {
                                        st.record_failure(&pid, "onUsage", &e);
                                    }
                                }
                            });
                            Some(tx)
                        } else {
                            None
                        };
                        (Some(pt), utx)
                    }
                    Err(e) => {
                        tracing::error!(plugin = %cfg.id, error = %e, "failed to spawn points worker");
                        (None, None)
                    }
                }
            } else {
                (None, None)
            };

            let events_filter = caps.events.as_ref().map(|v| v.iter().cloned().collect::<HashSet<_>>());
            let mut strategy_ids = Vec::new();
            for s in &caps.strategies {
                strategy_ids.push(format!("{}/{}", discovered.short_name, s));
            }

            has_request_hooks |= caps.hooks.iter().any(|h| matches!(h, HookKind::OnRequest | HookKind::OnAccount | HookKind::OnProvider));
            has_event_hooks |= caps.hooks.contains(&HookKind::OnEvent);
            has_response_hooks |= caps.hooks.contains(&HookKind::OnResponse);

            let lp = Arc::new(LoadedPlugin {
                cfg: cfg.clone(),
                discovered,
                caps,
                events_filter,
                strategy_ids: strategy_ids.clone(),
                pool: Mutex::new(vec![first]),
                points,
                usage_tx,
                stats,
                load_limit: self.timeouts.load,
                usage_limit: self.timeouts.usage,
            });
            for s in &lp.caps.strategies {
                strategies.insert(lp.routing_id(s), (lp.clone(), s.clone()));
            }
            for ag in &lp.caps.agents {
                if agents.contains_key(&ag.id) {
                    tracing::warn!(plugin = %cfg.id, agent = %ag.id, "duplicate plugin agent id ignored");
                    continue;
                }
                agents.insert(ag.id.clone(), (lp.clone(), ag.clone()));
            }
            loaded.push(lp);
        }

        self.sidecar.configure(provider_plugins.clone());
        let snap = Arc::new(Snapshot {
            loaded,
            provider_plugins,
            errors,
            disabled,
            strategies,
            agents,
            has_request_hooks,
            has_event_hooks,
            has_response_hooks,
        });
        match self.snapshot.write() {
            Ok(mut g) => *g = snap,
            Err(p) => *p.into_inner() = snap,
        }
    }

    fn current(&self) -> Arc<Snapshot> {
        match self.snapshot.read() {
            Ok(g) => g.clone(),
            Err(p) => p.into_inner().clone(),
        }
    }

    /// Start a per-request middleware session. Returns `None` with zero overhead
    /// when no loaded plugin exports request/account/provider/event/response hooks.
    pub fn begin_request(&self, info: RequestInfo) -> Option<MiddlewareSession> {
        let snap = self.current();
        if !snap.has_request_hooks && !snap.has_event_hooks && !snap.has_response_hooks {
            return None;
        }
        let n = snap.loaded.len();
        let info_json = serde_json::to_string(&info).unwrap_or_else(|_| "{}".into());
        Some(MiddlewareSession {
            snap,
            ref_key: self.ref_key.clone(),
            timeouts: self.timeouts,
            info_json,
            handles: vec![None; n],
            out: vec![false; n],
        })
    }

    /// Non-blocking enqueue of a usage ledger row to all plugins exporting `onUsage`.
    pub fn record_usage(&self, row: &UsageRow) {
        let snap = self.current();
        if snap.loaded.iter().all(|p| p.usage_tx.is_none()) {
            return;
        }
        let Ok(json) = serde_json::to_string(row) else {
            return;
        };
        for p in &snap.loaded {
            if let Some(tx) = &p.usage_tx
                && tx.try_send(json.clone()).is_err()
            {
                p.stats.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn statuses(&self) -> Vec<PluginStatus> {
        let snap = self.current();
        let mut out = Vec::with_capacity(snap.loaded.len() + snap.errors.len() + snap.disabled.len());
        let loaded_ids: HashSet<String> = snap.loaded.iter().map(|p| p.cfg.id.clone()).collect();
        for p in &snap.loaded {
            let calls = p.stats.calls.load(Ordering::Relaxed);
            let nanos = p.stats.nanos.load(Ordering::Relaxed);
            let avg_micros = if calls > 0 { (nanos as f64) / (calls as f64) / 1000.0 } else { 0.0 };
            let last_error = p.stats.last_error.read().ok().and_then(|g| g.clone());
            out.push(PluginStatus {
                id: p.cfg.id.clone(),
                path: p.cfg.path.clone(),
                kind: discovery::classify(&p.cfg).as_str().to_string(),
                enabled: true,
                hooks: p.caps.hooks.iter().map(|h| h.as_str().to_string()).collect(),
                events: p.caps.events.clone(),
                strategies: p.strategy_ids.clone(),
                agents: p.caps.agents.iter().map(|a| a.id.clone()).collect(),
                usage: p.caps.has_usage,
                calls,
                avg_micros,
                failures: p.stats.failures.load(Ordering::Relaxed),
                orders: p.stats.orders.load(Ordering::Relaxed),
                rows: p.stats.rows.load(Ordering::Relaxed),
                dropped: p.stats.dropped.load(Ordering::Relaxed),
                error: None,
                last_error,
            });
        }
        for cfg in &snap.provider_plugins {
            if loaded_ids.contains(&cfg.id) {
                continue;
            }
            out.push(PluginStatus {
                id: cfg.id.clone(),
                path: cfg.path.clone(),
                kind: "provider".into(),
                enabled: true,
                hooks: Vec::new(),
                events: None,
                strategies: Vec::new(),
                agents: Vec::new(),
                usage: false,
                calls: 0,
                avg_micros: 0.0,
                failures: 0,
                orders: 0,
                rows: 0,
                dropped: 0,
                error: None,
                last_error: None,
            });
        }
        for (cfg, err) in &snap.errors {
            out.push(PluginStatus {
                id: cfg.id.clone(),
                path: cfg.path.clone(),
                kind: discovery::classify(cfg).as_str().to_string(),
                enabled: true,
                hooks: Vec::new(),
                events: None,
                strategies: Vec::new(),
                agents: Vec::new(),
                usage: false,
                calls: 0,
                avg_micros: 0.0,
                failures: 0,
                orders: 0,
                rows: 0,
                dropped: 0,
                error: Some(err.clone()),
                last_error: None,
            });
        }
        for cfg in &snap.disabled {
            out.push(PluginStatus {
                id: cfg.id.clone(),
                path: cfg.path.clone(),
                kind: discovery::classify(cfg).as_str().to_string(),
                enabled: false,
                hooks: Vec::new(),
                events: None,
                strategies: Vec::new(),
                agents: Vec::new(),
                usage: false,
                calls: 0,
                avg_micros: 0.0,
                failures: 0,
                orders: 0,
                rows: 0,
                dropped: 0,
                error: None,
                last_error: None,
            });
        }
        out
    }

    pub fn strategies(&self) -> Vec<StrategyInfo> {
        let snap = self.current();
        let mut out: Vec<_> = snap
            .strategies
            .iter()
            .map(|(id, (lp, name))| StrategyInfo { id: id.clone(), name: name.clone(), plugin: lp.cfg.id.clone() })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    pub fn ref_key(&self) -> &[u8] {
        &self.ref_key
    }

    pub fn custom_agents(&self) -> Vec<CustomAgentSpec> {
        let snap = self.current();
        let mut out: Vec<CustomAgentSpec> = snap.agents.values().map(|(_, spec)| spec.clone()).collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    pub fn find_custom_agent(&self, id: &str) -> Option<CustomAgentSpec> {
        let snap = self.current();
        snap.agents.get(&id.trim().to_ascii_lowercase()).map(|(_, spec)| spec.clone())
    }
}

impl CustomAgentHooks for PluginManager {
    fn connect(&self, agent_id: &str, current: &str, opts_json: &str) -> Result<(String, Option<String>), String> {
        let snap = self.current();
        let (lp, _) = snap.agents.get(agent_id).ok_or_else(|| format!("unknown plugin agent {agent_id:?}"))?;
        let pt = lp.points.as_ref().ok_or_else(|| format!("plugin {} has no active worker", lp.cfg.id))?;
        pt.call_agent_connect(agent_id.to_string(), current.to_string(), opts_json.to_string(), self.timeouts.load)
    }

    fn disconnect(&self, agent_id: &str, current: &str, previous: Option<&str>) -> Result<String, String> {
        let snap = self.current();
        let (lp, _) = snap.agents.get(agent_id).ok_or_else(|| format!("unknown plugin agent {agent_id:?}"))?;
        let pt = lp.points.as_ref().ok_or_else(|| format!("plugin {} has no active worker", lp.cfg.id))?;
        pt.call_agent_disconnect(
            agent_id.to_string(),
            current.to_string(),
            previous.map(str::to_string),
            self.timeouts.load,
        )
    }

    fn check(&self, agent_id: &str, current: &str, state_json: &str) -> Result<Vec<String>, String> {
        let snap = self.current();
        let (lp, _) = snap.agents.get(agent_id).ok_or_else(|| format!("unknown plugin agent {agent_id:?}"))?;
        let pt = lp.points.as_ref().ok_or_else(|| format!("plugin {} has no active worker", lp.cfg.id))?;
        pt.call_agent_check(agent_id.to_string(), current.to_string(), state_json.to_string(), self.timeouts.request)
    }
}

impl StrategyResolver for PluginManager {
    fn order(&self, strategy_id: &str, pool: &str, seats: &[Seat]) -> Option<Vec<usize>> {
        let snap = self.current();
        let (lp, name) = snap.strategies.get(strategy_id)?;
        let pt = lp.points.as_ref()?;
        let seats_json = serde_json::to_string(seats).ok()?;
        let _ = lp.usage_limit;
        match pt.call_strategy(name.clone(), pool.to_string(), seats_json, lp.discovered.options_json.clone(), self.timeouts.strategy) {
            Ok(perm) => {
                lp.stats.orders.fetch_add(1, Ordering::Relaxed);
                Some(perm)
            }
            Err(e) => {
                lp.stats.record_failure(&lp.cfg.id, &format!("strategies.{name}"), &e);
                None
            }
        }
    }
}

/// Per-request handle holding one pooled QuickJS runtime per invoked middleware
/// so `ctx.state` is preserved across `onRequest` -> `onAccount` -> `onProvider`
/// -> `onEvent` -> `onResponse`.
pub struct MiddlewareSession {
    snap: Arc<Snapshot>,
    ref_key: Vec<u8>,
    timeouts: HookTimeouts,
    info_json: String,
    handles: Vec<Option<WorkerHandle>>,
    out: Vec<bool>,
}

impl MiddlewareSession {
    pub fn has_event_hooks(&self) -> bool {
        self.snap.has_event_hooks
    }

    pub fn has_response_hooks(&self) -> bool {
        self.snap.has_response_hooks
    }

    async fn acquire(&mut self, i: usize) -> Result<WorkerHandle, String> {
        if let Some(h) = &self.handles[i] {
            return Ok(h.clone());
        }
        let p = &self.snap.loaded[i];
        let h = p.checkout()?;
        if let Err(e) = h.begin_request(self.info_json.clone(), p.discovered.options_json.clone()).await {
            if e.contains("timed out") {
                self.out[i] = true;
            }
            return Err(e);
        }
        self.handles[i] = Some(h.clone());
        Ok(h)
    }

    pub async fn on_request(&mut self, mut body: Vec<u8>) -> Result<Vec<u8>, Reject> {
        for i in 0..self.snap.loaded.len() {
            if self.out[i] || !self.snap.loaded[i].has_hook(HookKind::OnRequest) {
                continue;
            }
            let start = Instant::now();
            let h = match self.acquire(i).await {
                Ok(h) => h,
                Err(e) => {
                    self.snap.loaded[i].stats.record_failure(&self.snap.loaded[i].cfg.id, "onRequest", &e);
                    continue;
                }
            };
            let outcome = h.call_hook(HookKind::OnRequest, body.clone(), Vec::new(), self.timeouts.request).await;
            let p = &self.snap.loaded[i];
            p.stats.record_call(start.elapsed());
            match outcome {
                HookOutcome::Unchanged => {}
                HookOutcome::Replaced(b) => body = b,
                HookOutcome::Dropped => {
                    p.stats.record_failure(&p.cfg.id, "onRequest", "returned null; a request can't be dropped");
                }
                HookOutcome::Rejected(r) => return Err(r),
                HookOutcome::TimedOut => {
                    self.out[i] = true;
                    p.stats.record_failure(&p.cfg.id, "onRequest", "took too long");
                }
                HookOutcome::Failed(e) => p.stats.record_failure(&p.cfg.id, "onRequest", &e),
            }
        }
        Ok(body)
    }

    /// Runs `onAccount` hooks before trying a candidate. Returns `Some(plugin_id)`
    /// when a middleware returns `{skip: true}`.
    pub async fn on_account(&mut self, acct: &AccountHookInfo) -> Option<String> {
        for i in 0..self.snap.loaded.len() {
            if self.out[i] || !self.snap.loaded[i].has_hook(HookKind::OnAccount) {
                continue;
            }
            let start = Instant::now();
            let h = match self.acquire(i).await {
                Ok(h) => h,
                Err(e) => {
                    self.snap.loaded[i].stats.record_failure(&self.snap.loaded[i].cfg.id, "onAccount", &e);
                    continue;
                }
            };
            let ref_id = account_ref::compute(&self.ref_key, &self.snap.loaded[i].cfg.id, &acct.provider, &acct.account_id);
            let payload = serde_json::json!({
                "ref": ref_id,
                "provider": acct.provider,
                "name": acct.name,
                "kind": acct.kind,
                "model": acct.model,
            });
            let payload_str = payload.to_string();
            let outcome = h
                .call_hook(
                    HookKind::OnAccount,
                    payload_str.clone().into_bytes(),
                    vec![("account", payload_str)],
                    self.timeouts.request,
                )
                .await;
            let p = &self.snap.loaded[i];
            p.stats.record_call(start.elapsed());
            match outcome {
                HookOutcome::Replaced(b) => {
                    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&b)
                        && v.get("skip").and_then(serde_json::Value::as_bool) == Some(true)
                    {
                        return Some(p.cfg.id.clone());
                    }
                }
                HookOutcome::TimedOut => {
                    self.out[i] = true;
                    p.stats.record_failure(&p.cfg.id, "onAccount", "took too long");
                }
                HookOutcome::Failed(e) => p.stats.record_failure(&p.cfg.id, "onAccount", &e),
                HookOutcome::Unchanged | HookOutcome::Dropped | HookOutcome::Rejected(_) => {}
            }
        }
        None
    }

    pub async fn on_provider(&mut self, mut body: Vec<u8>, provider: &ProviderHookInfo) -> Vec<u8> {
        let prov_json = serde_json::to_string(provider).unwrap_or_else(|_| "{}".into());
        for i in 0..self.snap.loaded.len() {
            if self.out[i] || !self.snap.loaded[i].has_hook(HookKind::OnProvider) {
                continue;
            }
            let start = Instant::now();
            let h = match self.acquire(i).await {
                Ok(h) => h,
                Err(e) => {
                    self.snap.loaded[i].stats.record_failure(&self.snap.loaded[i].cfg.id, "onProvider", &e);
                    continue;
                }
            };
            let outcome = h
                .call_hook(HookKind::OnProvider, body.clone(), vec![("provider", prov_json.clone())], self.timeouts.request)
                .await;
            let p = &self.snap.loaded[i];
            p.stats.record_call(start.elapsed());
            match outcome {
                HookOutcome::Unchanged => {}
                HookOutcome::Replaced(b) => body = b,
                HookOutcome::Dropped => p.stats.record_failure(&p.cfg.id, "onProvider", "returned null; a request can't be dropped"),
                HookOutcome::TimedOut => {
                    self.out[i] = true;
                    p.stats.record_failure(&p.cfg.id, "onProvider", "took too long");
                }
                HookOutcome::Failed(e) => p.stats.record_failure(&p.cfg.id, "onProvider", &e),
                HookOutcome::Rejected(_) => {}
            }
        }
        body
    }

    pub async fn on_event(&mut self, event_name: &str, mut data: Vec<u8>) -> EventAction {
        let mut changed = false;
        for i in 0..self.snap.loaded.len() {
            if self.out[i] || !self.snap.loaded[i].has_hook(HookKind::OnEvent) || !self.snap.loaded[i].wants_event(event_name) {
                continue;
            }
            let start = Instant::now();
            let h = match self.acquire(i).await {
                Ok(h) => h,
                Err(e) => {
                    self.snap.loaded[i].stats.record_failure(&self.snap.loaded[i].cfg.id, "onEvent", &e);
                    continue;
                }
            };
            let outcome = h.call_hook(HookKind::OnEvent, data.clone(), Vec::new(), self.timeouts.event).await;
            let p = &self.snap.loaded[i];
            p.stats.record_call(start.elapsed());
            match outcome {
                HookOutcome::Unchanged => {}
                HookOutcome::Replaced(b) => {
                    data = b;
                    changed = true;
                }
                HookOutcome::Dropped => return EventAction::Drop,
                HookOutcome::TimedOut => {
                    self.out[i] = true;
                    p.stats.record_failure(&p.cfg.id, "onEvent", "took too long");
                }
                HookOutcome::Failed(e) => p.stats.record_failure(&p.cfg.id, "onEvent", &e),
                HookOutcome::Rejected(_) => {}
            }
        }
        if changed { EventAction::Replace(data) } else { EventAction::Keep }
    }

    pub async fn on_response(&mut self, mut body: Vec<u8>, status: u16) -> Vec<u8> {
        let status_json = status.to_string();
        for i in 0..self.snap.loaded.len() {
            if self.out[i] || !self.snap.loaded[i].has_hook(HookKind::OnResponse) {
                continue;
            }
            let start = Instant::now();
            let h = match self.acquire(i).await {
                Ok(h) => h,
                Err(e) => {
                    self.snap.loaded[i].stats.record_failure(&self.snap.loaded[i].cfg.id, "onResponse", &e);
                    continue;
                }
            };
            let outcome = h
                .call_hook(HookKind::OnResponse, body.clone(), vec![("status", status_json.clone())], self.timeouts.response)
                .await;
            let p = &self.snap.loaded[i];
            p.stats.record_call(start.elapsed());
            match outcome {
                HookOutcome::Unchanged => {}
                HookOutcome::Replaced(b) => body = b,
                HookOutcome::Dropped => p.stats.record_failure(&p.cfg.id, "onResponse", "returned null; a whole reply can't be dropped"),
                HookOutcome::TimedOut => {
                    self.out[i] = true;
                    p.stats.record_failure(&p.cfg.id, "onResponse", "took too long");
                }
                HookOutcome::Failed(e) => p.stats.record_failure(&p.cfg.id, "onResponse", &e),
                HookOutcome::Rejected(_) => {}
            }
        }
        body
    }
}

impl Drop for MiddlewareSession {
    fn drop(&mut self) {
        for (i, slot) in self.handles.iter_mut().enumerate() {
            if let Some(h) = slot.take() {
                if self.out[i] {
                    // Drop timed-out worker instead of returning it to the pool.
                    drop(h);
                } else {
                    self.snap.loaded[i].checkin(h);
                }
            }
        }
    }
}
