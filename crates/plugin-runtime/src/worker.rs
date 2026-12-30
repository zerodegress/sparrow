//! Dedicated-thread QuickJS-NG worker implementing Magpie's `*.middleware.js`
//! and `*.gateway.js` runtime contract without enabling `rquickjs/parallel`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::{Context, Ctx, Error as JsError, Function, Module, Object, Persistent, Promise, Runtime, Value};
use tokio::sync::oneshot;

use sparrow_wiring::{AgentKind, CustomAgentFields, CustomAgentFormat, CustomAgentSpec};
use std::str::FromStr;

use crate::bigint::{restore_unsafe_ints, scan_unsafe_ints};
use crate::discovery::{DiscoveredPlugin, is_valid_strategy_name};
use crate::{HookKind, Reject};

const MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;
const MAX_STACK_BYTES: usize = 2 * 1024 * 1024;
const MAX_LOG_LINES_PER_MIN: u64 = 60;
const MAX_LOG_MSG_CHARS: usize = 2000;

static EPOCH: OnceLock<Instant> = OnceLock::new();

fn now_ms() -> u64 {
    // Always >= 1 so 0 can represent "disarmed".
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

#[derive(Debug, Clone, Default)]
pub struct WorkerCapabilities {
    pub hooks: Vec<HookKind>,
    pub events: Option<Vec<String>>,
    pub strategies: Vec<String>,
    pub agents: Vec<CustomAgentSpec>,
    pub has_usage: bool,
}

#[derive(Debug)]
pub enum HookOutcome {
    Unchanged,
    Replaced(Vec<u8>),
    Dropped,
    Rejected(Reject),
    TimedOut,
    Failed(String),
}

pub enum WorkerCmd {
    BeginRequest {
        info_json: String,
        options_json: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    CallHook {
        hook: HookKind,
        data_json: Vec<u8>,
        /// Optional `(key, json_value)` pairs assigned to `ctx` right before invoking the hook.
        ctx_updates: Vec<(&'static str, String)>,
        limit: Duration,
        reply: oneshot::Sender<HookOutcome>,
    },
    EndRequest,
    CallStrategy {
        name: String,
        pool: String,
        seats_json: String,
        options_json: String,
        limit: Duration,
        reply: mpsc::Sender<Result<Vec<usize>, String>>,
    },
    CallUsage {
        row_json: String,
        options_json: String,
        limit: Duration,
        reply: mpsc::Sender<Result<(), String>>,
    },
    CallAgentConnect {
        agent_id: String,
        current: String,
        opts_json: String,
        limit: Duration,
        reply: mpsc::Sender<Result<(String, Option<String>), String>>,
    },
    CallAgentDisconnect {
        agent_id: String,
        current: String,
        previous: Option<String>,
        limit: Duration,
        reply: mpsc::Sender<Result<String, String>>,
    },
    CallAgentCheck {
        agent_id: String,
        current: String,
        state_json: String,
        limit: Duration,
        reply: mpsc::Sender<Result<Vec<String>, String>>,
    },
}

#[derive(Clone)]
pub struct WorkerHandle {
    tx: mpsc::Sender<WorkerCmd>,
    pub caps: WorkerCapabilities,
}

impl WorkerHandle {
    pub fn spawn(plugin: DiscoveredPlugin, load_limit: Duration) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel::<WorkerCmd>();
        let (init_tx, init_rx) = mpsc::channel::<Result<WorkerCapabilities, String>>();
        let thread_name = format!("sparrow-js-{}", plugin.short_name.chars().take(12).collect::<String>());
        thread::Builder::new()
            .name(thread_name)
            .spawn(move || run_worker(plugin, load_limit, rx, init_tx))
            .map_err(|e| format!("failed to spawn JS worker thread: {e}"))?;
        let caps = init_rx.recv().map_err(|_| "JS worker exited during initialization".to_string())??;
        Ok(Self { tx, caps })
    }

    pub async fn begin_request(&self, info_json: String, options_json: String) -> Result<(), String> {
        let (reply, rx) = oneshot::channel();
        self.tx.send(WorkerCmd::BeginRequest { info_json, options_json, reply }).map_err(|_| "JS worker closed".to_string())?;
        rx.await.map_err(|_| "JS worker dropped reply".to_string())?
    }

    pub async fn call_hook(
        &self,
        hook: HookKind,
        data_json: Vec<u8>,
        ctx_updates: Vec<(&'static str, String)>,
        limit: Duration,
    ) -> HookOutcome {
        let (reply, rx) = oneshot::channel();
        if self.tx.send(WorkerCmd::CallHook { hook, data_json, ctx_updates, limit, reply }).is_err() {
            return HookOutcome::Failed("JS worker closed".into());
        }
        rx.await.unwrap_or_else(|_| HookOutcome::Failed("JS worker dropped reply".into()))
    }

    pub fn end_request(&self) {
        let _ = self.tx.send(WorkerCmd::EndRequest);
    }

    pub fn call_strategy(&self, name: String, pool: String, seats_json: String, options_json: String, limit: Duration) -> Result<Vec<usize>, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(WorkerCmd::CallStrategy { name, pool, seats_json, options_json, limit, reply })
            .map_err(|_| "JS worker closed".to_string())?;
        rx.recv_timeout(limit + Duration::from_millis(500)).map_err(|_| "strategy timed out".to_string())?
    }

    pub fn call_usage(&self, row_json: String, options_json: String, limit: Duration) -> Result<(), String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(WorkerCmd::CallUsage { row_json, options_json, limit, reply })
            .map_err(|_| "JS worker closed".to_string())?;
        rx.recv_timeout(limit + Duration::from_millis(500)).map_err(|_| "onUsage timed out".to_string())?
    }

    pub fn call_agent_connect(&self, agent_id: String, current: String, opts_json: String, limit: Duration) -> Result<(String, Option<String>), String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(WorkerCmd::CallAgentConnect { agent_id, current, opts_json, limit, reply })
            .map_err(|_| "JS worker closed".to_string())?;
        rx.recv_timeout(limit + Duration::from_millis(500)).map_err(|_| "agent connect timed out".to_string())?
    }

    pub fn call_agent_disconnect(&self, agent_id: String, current: String, previous: Option<String>, limit: Duration) -> Result<String, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(WorkerCmd::CallAgentDisconnect { agent_id, current, previous, limit, reply })
            .map_err(|_| "JS worker closed".to_string())?;
        rx.recv_timeout(limit + Duration::from_millis(500)).map_err(|_| "agent disconnect timed out".to_string())?
    }

    pub fn call_agent_check(&self, agent_id: String, current: String, state_json: String, limit: Duration) -> Result<Vec<String>, String> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(WorkerCmd::CallAgentCheck { agent_id, current, state_json, limit, reply })
            .map_err(|_| "JS worker closed".to_string())?;
        rx.recv_timeout(limit + Duration::from_millis(500)).map_err(|_| "agent check timed out".to_string())?
    }
}

struct ScopedResolver {
    root: PathBuf,
}

impl Resolver for ScopedResolver {
    fn resolve<'js>(&mut self, _ctx: &Ctx<'js>, base: &str, name: &str, _attrs: Option<ImportAttributes<'js>>) -> rquickjs::Result<String> {
        if !name.starts_with("./") && !name.starts_with("../") {
            return Err(JsError::new_resolving(base, name));
        }
        let base_dir = Path::new(base).parent().unwrap_or(&self.root);
        let candidate = base_dir.join(name);
        let canon = candidate.canonicalize().map_err(|_| JsError::new_resolving(base, name))?;
        if !canon.starts_with(&self.root) {
            return Err(JsError::new_resolving(base, name));
        }
        Ok(canon.to_string_lossy().into_owned())
    }
}

struct ScopedLoader {
    root: PathBuf,
}

impl Loader for ScopedLoader {
    fn load<'js>(&mut self, ctx: &Ctx<'js>, name: &str, _attrs: Option<ImportAttributes<'js>>) -> rquickjs::Result<Module<'js, Declared>> {
        let path = PathBuf::from(name).canonicalize().map_err(|_| JsError::new_loading(name))?;
        if !path.starts_with(&self.root) {
            return Err(JsError::new_loading(name));
        }
        let source = std::fs::read_to_string(&path).map_err(|_| JsError::new_loading(name))?;
        Module::declare(ctx.clone(), name, source)
    }
}

struct RateLimiter {
    packed: AtomicI64,
}

impl RateLimiter {
    fn new() -> Self {
        Self { packed: AtomicI64::new(0) }
    }
    fn allow(&self) -> bool {
        let minute = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() / 60).unwrap_or(0) as i64;
        loop {
            let cur = self.packed.load(Ordering::Relaxed);
            let (at, count) = (cur >> 16, (cur & 0xffff) as u64);
            let next_count = if at == minute { count } else { 0 };
            if next_count >= MAX_LOG_LINES_PER_MIN {
                return false;
            }
            let next = (minute << 16) | ((next_count + 1) as i64);
            if self.packed.compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
                return true;
            }
        }
    }
}

fn format_js_error(ctx: &Ctx<'_>, err: JsError) -> String {
    match err {
        JsError::Exception => {
            let exc = ctx.catch();
            if let Some(obj) = exc.as_object() {
                let name: String = obj.get("name").unwrap_or_else(|_| "Error".into());
                let msg: String = obj.get("message").unwrap_or_default();
                if msg.is_empty() { name } else { format!("{name}: {msg}") }
            } else if let Some(s) = exc.as_string() {
                s.to_string().unwrap_or_else(|_| "Error".into())
            } else {
                "uncaught JS exception".into()
            }
        }
        other => other.to_string(),
    }
}

fn install_console(ctx: &Ctx<'_>, plugin_name: &str) -> rquickjs::Result<()> {
    let console = Object::new(ctx.clone())?;
    let limiter = Arc::new(RateLimiter::new());
    for level in ["log", "info", "debug", "warn", "error"] {
        let pname = plugin_name.to_string();
        let lim = limiter.clone();
        let lvl = level;
        let f = Function::new(ctx.clone(), move |ctx: Ctx<'_>, args: rquickjs::function::Rest<Value<'_>>| {
            let _ = &ctx;
            if !lim.allow() {
                return;
            }
            let mut parts = Vec::with_capacity(args.0.len());
            for a in args.0 {
                if let Some(s) = a.as_string() {
                    parts.push(s.to_string().unwrap_or_default());
                } else if let Ok(Some(j)) = a.ctx().json_stringify(&a) {
                    parts.push(j.to_string().unwrap_or_default());
                } else {
                    parts.push(format!("{:?}", a.type_of()));
                }
            }
            let mut msg = parts.join(" ");
            if msg.chars().count() > MAX_LOG_MSG_CHARS {
                msg = msg.chars().take(MAX_LOG_MSG_CHARS).collect::<String>() + "…";
            }
            match lvl {
                "error" => tracing::error!(plugin = %pname, "{msg}"),
                "warn" => tracing::warn!(plugin = %pname, "{msg}"),
                "debug" => tracing::debug!(plugin = %pname, "{msg}"),
                _ => tracing::info!(plugin = %pname, "{msg}"),
            }
        })?;
        console.set(level, f)?;
    }
    ctx.globals().set("console", console)?;
    Ok(())
}

fn find_export<'js>(ns: &Object<'js>, default_obj: Option<&Object<'js>>, name: &str) -> Option<Value<'js>> {
    if let Ok(v) = ns.get::<_, Value<'js>>(name)
        && !v.is_undefined()
    {
        return Some(v);
    }
    if let Some(d) = default_obj
        && let Ok(v) = d.get::<_, Value<'js>>(name)
        && !v.is_undefined()
    {
        return Some(v);
    }
    None
}

fn find_fn<'js>(
    ctx: &Ctx<'js>,
    ns: &Object<'js>,
    default_obj: Option<&Object<'js>>,
    name: &str,
) -> Option<Persistent<Function<'static>>> {
    let v = find_export(ns, default_obj, name)?;
    let f = v.into_function()?;
    Some(Persistent::save(ctx, f))
}

fn settle_value<'js>(val: Value<'js>) -> rquickjs::Result<Value<'js>> {
    if let Some(p) = val.as_promise() {
        p.clone().finish::<Value<'js>>()
    } else {
        Ok(val)
    }
}

struct Guard {
    deadline: Arc<AtomicU64>,
    timed_out: Arc<AtomicBool>,
}

impl Guard {
    fn arm(&self, limit: Duration) {
        self.timed_out.store(false, Ordering::Relaxed);
        let d = now_ms().saturating_add(limit.as_millis().max(1) as u64);
        self.deadline.store(d, Ordering::Relaxed);
    }
    fn disarm(&self) -> bool {
        self.deadline.store(0, Ordering::Relaxed);
        self.timed_out.swap(false, Ordering::Relaxed)
    }
}

struct CompiledAgentHooks {
    connect: Option<Persistent<Function<'static>>>,
    disconnect: Option<Persistent<Function<'static>>>,
    check: Option<Persistent<Function<'static>>>,
}

struct CompiledHooks {
    hooks: HashMap<HookKind, Persistent<Function<'static>>>,
    strategies: HashMap<String, Persistent<Function<'static>>>,
    agents: HashMap<String, CompiledAgentHooks>,
    on_usage: Option<Persistent<Function<'static>>>,
}

fn is_valid_agent_id(id: &str) -> bool {
    let mut chars = id.chars();
    let Some(first) = chars.next() else { return false };
    first.is_ascii_lowercase()
        || first.is_ascii_digit()
            && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
}

fn parse_agent_spec<'js>(
    ctx: &Ctx<'js>,
    plugin_id: &str,
    obj: &Object<'js>,
) -> Result<(CustomAgentSpec, CompiledAgentHooks), String> {
    let id: String = obj.get("id").map_err(|_| "agent definition missing string `id`".to_string())?;
    let id = id.trim().to_ascii_lowercase();
    if !is_valid_agent_id(&id) {
        return Err(format!("invalid agent id {id:?}; use lowercase letters, digits, '-' or '_'"));
    }
    if AgentKind::from_str(&id).is_ok() {
        return Err(format!("agent id {id:?} conflicts with built-in agent"));
    }
    let name: String = obj.get::<_, Option<String>>("name").ok().flatten().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| id.clone());
    let description: Option<String> = obj.get::<_, Option<String>>("description").ok().flatten();
    let color: Option<String> = obj.get::<_, Option<String>>("color").ok().flatten();
    let glyph: Option<String> = obj.get::<_, Option<String>>("glyph").ok().flatten();
    let binary: Option<String> = obj.get::<_, Option<String>>("binary").ok().flatten();
    let config_path: String = obj
        .get::<_, Option<String>>("configPath")
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("agent {id:?} missing string `configPath`"))?;
    let base_url_suffix: String = obj
        .get::<_, Option<String>>("baseUrlSuffix")
        .ok()
        .flatten()
        .unwrap_or_else(|| "/v1".into());
    let fmt_str: String = obj
        .get::<_, Option<String>>("format")
        .ok()
        .flatten()
        .unwrap_or_else(|| "json".into())
        .to_ascii_lowercase();
    let format = match fmt_str.as_str() {
        "json" => CustomAgentFormat::Json,
        "jsonc" => CustomAgentFormat::Jsonc,
        "toml" => CustomAgentFormat::Toml,
        "env" => CustomAgentFormat::Env,
        "text" | "yaml" | "yml" | "ini" => CustomAgentFormat::Text,
        other => return Err(format!("agent {id:?} has unsupported format {other:?}")),
    };
    let fields: Option<CustomAgentFields> = match obj.get::<_, Value<'js>>("fields").ok() {
        Some(v) if v.is_object() => {
            let s = ctx
                .json_stringify(&v)
                .map_err(|e| format_js_error(ctx, e))?
                .and_then(|j| j.to_string().ok())
                .unwrap_or_else(|| "{}".into());
            Some(serde_json::from_str(&s).map_err(|e| format!("agent {id:?} invalid `fields`: {e}"))?)
        }
        _ => None,
    };
    let connect = obj.get::<_, Option<Function<'js>>>("connect").ok().flatten().map(|f| Persistent::save(ctx, f));
    let disconnect = obj.get::<_, Option<Function<'js>>>("disconnect").ok().flatten().map(|f| Persistent::save(ctx, f));
    let check = obj.get::<_, Option<Function<'js>>>("check").ok().flatten().map(|f| Persistent::save(ctx, f));
    if fields.is_none() && connect.is_none() {
        return Err(format!("agent {id:?} must declare either `fields` or a `connect` hook"));
    }
    let spec = CustomAgentSpec {
        id,
        name,
        description,
        color,
        glyph,
        plugin: plugin_id.to_string(),
        config_path,
        binary,
        format,
        base_url_suffix,
        fields,
        has_connect_hook: connect.is_some(),
        has_disconnect_hook: disconnect.is_some(),
        has_check_hook: check.is_some(),
    };
    Ok((spec, CompiledAgentHooks { connect, disconnect, check }))
}

fn run_worker(
    plugin: DiscoveredPlugin,
    load_limit: Duration,
    rx: mpsc::Receiver<WorkerCmd>,
    init_tx: mpsc::Sender<Result<WorkerCapabilities, String>>,
) {
    let rt = match Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            let _ = init_tx.send(Err(format!("failed to create QuickJS runtime: {e}")));
            return;
        }
    };
    rt.set_memory_limit(MEMORY_LIMIT_BYTES);
    rt.set_max_stack_size(MAX_STACK_BYTES);
    rt.set_loader(ScopedResolver { root: plugin.root_dir.clone() }, ScopedLoader { root: plugin.root_dir.clone() });

    let deadline = Arc::new(AtomicU64::new(0));
    let timed_out = Arc::new(AtomicBool::new(false));
    {
        let dl = deadline.clone();
        let to = timed_out.clone();
        rt.set_interrupt_handler(Some(Box::new(move || {
            let d = dl.load(Ordering::Relaxed);
            if d != 0 && now_ms() >= d {
                to.store(true, Ordering::Relaxed);
                true
            } else {
                false
            }
        })));
    }
    let guard = Guard { deadline, timed_out };

    let ctx = match Context::full(&rt) {
        Ok(c) => c,
        Err(e) => {
            let _ = init_tx.send(Err(format!("failed to create QuickJS context: {e}")));
            return;
        }
    };

    let init_result = ctx.with(|ctx| -> Result<(CompiledHooks, WorkerCapabilities), String> {
        install_console(&ctx, &plugin.short_name).map_err(|e| format_js_error(&ctx, e))?;
        let source = std::fs::read_to_string(&plugin.entry_file).map_err(|e| format!("read {}: {e}", plugin.entry_file.display()))?;
        let name = plugin.entry_file.to_string_lossy().into_owned();

        guard.arm(load_limit);
        let load_res: rquickjs::Result<Object<'_>> = (|| {
            let declared = Module::declare(ctx.clone(), name, source)?;
            let (evaluated, promise): (_, Promise<'_>) = declared.eval()?;
            promise.finish::<()>()?;
            evaluated.namespace()
        })();
        let was_timeout = guard.disarm();
        let ns = match (was_timeout, load_res) {
            (true, _) => return Err("module load timed out".into()),
            (false, Err(e)) => return Err(format_js_error(&ctx, e)),
            (false, Ok(ns)) => ns,
        };

        let default_obj = ns.get::<_, Option<Object<'_>>>("default").ok().flatten();
        let mut hooks = HashMap::new();
        let mut hook_list = Vec::new();
        for (kind, js_name) in [
            (HookKind::OnRequest, "onRequest"),
            (HookKind::OnAccount, "onAccount"),
            (HookKind::OnProvider, "onProvider"),
            (HookKind::OnEvent, "onEvent"),
            (HookKind::OnResponse, "onResponse"),
        ] {
            if let Some(f) = find_fn(&ctx, &ns, default_obj.as_ref(), js_name) {
                hooks.insert(kind, f);
                hook_list.push(kind);
            }
        }
        let on_usage = find_fn(&ctx, &ns, default_obj.as_ref(), "onUsage");

        let events = find_export(&ns, default_obj.as_ref(), "events").and_then(|v| {
            let arr = v.into_array()?;
            let mut out = Vec::new();
            for s in arr.iter::<String>().flatten() {
                out.push(s);
            }
            Some(out)
        });

        let mut strategies = HashMap::new();
        let mut strategy_names = Vec::new();
        if let Some(strat_val) = find_export(&ns, default_obj.as_ref(), "strategies") {
            let Some(strat_obj) = strat_val.into_object() else {
                return Err("strategies export must be an object".into());
            };
            for key_res in strat_obj.keys::<String>() {
                let sname = key_res.map_err(|e| format_js_error(&ctx, e))?;
                if !is_valid_strategy_name(&sname) {
                    return Err(format!("invalid strategy name {sname:?}"));
                }
                let entry: Value<'_> = strat_obj.get(&sname).map_err(|e| format_js_error(&ctx, e))?;
                let func = if let Some(f) = entry.as_function() {
                    Some(f.clone())
                } else if let Some(obj) = entry.as_object() {
                    obj.get::<_, Option<Function<'_>>>("order").ok().flatten()
                } else {
                    None
                };
                let Some(func) = func else {
                    return Err(format!("strategy {sname:?} must be a function or an object with an order function"));
                };
                strategies.insert(sname.clone(), Persistent::save(&ctx, func));
                strategy_names.push(sname);
            }
            strategy_names.sort();
        }

        let mut agent_hooks = HashMap::new();
        let mut agent_specs = Vec::new();
        if let Some(agents_val) = find_export(&ns, default_obj.as_ref(), "agents") {
            let Some(arr) = agents_val.into_array() else {
                return Err("agents export must be an array".into());
            };
            for item in arr.iter::<Object<'_>>() {
                let obj = item.map_err(|e| format_js_error(&ctx, e))?;
                let (spec, hk) = parse_agent_spec(&ctx, &plugin.id, &obj)?;
                agent_hooks.insert(spec.id.clone(), hk);
                agent_specs.push(spec);
            }
        } else if let Some(agent_val) = find_export(&ns, default_obj.as_ref(), "agent")
            && let Some(obj) = agent_val.into_object()
        {
            let (spec, hk) = parse_agent_spec(&ctx, &plugin.id, &obj)?;
            agent_hooks.insert(spec.id.clone(), hk);
            agent_specs.push(spec);
        }

        if hooks.is_empty() && strategies.is_empty() && agent_specs.is_empty() && on_usage.is_none() {
            return Err("exports none of onRequest, onAccount, onProvider, onEvent, onResponse, strategies, agents, or onUsage".into());
        }

        let caps = WorkerCapabilities {
            hooks: hook_list,
            events,
            strategies: strategy_names,
            agents: agent_specs,
            has_usage: on_usage.is_some(),
        };
        Ok((CompiledHooks { hooks, strategies, agents: agent_hooks, on_usage }, caps))
    });

    let compiled = match init_result {
        Ok((c, caps)) => {
            let _ = init_tx.send(Ok(caps));
            c
        }
        Err(e) => {
            let _ = init_tx.send(Err(e));
            return;
        }
    };

    let mut req_ctx: Option<Persistent<Object<'static>>> = None;
    let reject_slot: Rc<RefCell<Option<Reject>>> = Rc::new(RefCell::new(None));

    while let Ok(cmd) = rx.recv() {
        match cmd {
            WorkerCmd::BeginRequest { info_json, options_json, reply } => {
                *reject_slot.borrow_mut() = None;
                let res = ctx.with(|ctx| -> Result<(), String> {
                    let info_val = ctx.json_parse(info_json.as_bytes()).map_err(|e| format_js_error(&ctx, e))?;
                    let obj = info_val.into_object().ok_or_else(|| "request info must be an object".to_string())?;
                    let opts_val = ctx.json_parse(options_json.as_bytes()).map_err(|e| format_js_error(&ctx, e))?;
                    obj.set("options", opts_val).map_err(|e| format_js_error(&ctx, e))?;
                    obj.set("state", Object::new(ctx.clone()).map_err(|e| format_js_error(&ctx, e))?)
                        .map_err(|e| format_js_error(&ctx, e))?;

                    let slot = reject_slot.clone();
                    let reject_fn = Function::new(ctx.clone(), move |status: Option<f64>, msg: Option<String>| {
                        let code = status.map(|n| n as u16).filter(|&n| (400..=599).contains(&n)).unwrap_or(403);
                        let message = msg.unwrap_or_else(|| "rejected by gateway middleware".into());
                        let mut g = slot.borrow_mut();
                        if g.is_none() {
                            *g = Some(Reject { status: code, message });
                        }
                    })
                    .map_err(|e| format_js_error(&ctx, e))?;
                    obj.set("reject", reject_fn).map_err(|e| format_js_error(&ctx, e))?;
                    req_ctx = Some(Persistent::save(&ctx, obj));
                    Ok(())
                });
                let _ = reply.send(res);
            }
            WorkerCmd::CallHook { hook, data_json, ctx_updates, limit, reply } => {
                let outcome = ctx.with(|ctx| -> HookOutcome {
                    let Some(pf) = compiled.hooks.get(&hook) else {
                        return HookOutcome::Unchanged;
                    };
                    let Ok(func) = pf.clone().restore(&ctx) else {
                        return HookOutcome::Failed("lost hook reference".into());
                    };
                    let Ok(ctx_obj) = req_ctx.as_ref().ok_or(()).and_then(|p| p.clone().restore(&ctx).map_err(|_| ())) else {
                        return HookOutcome::Failed("missing request ctx".into());
                    };
                    for (k, json_v) in ctx_updates {
                        if let Ok(v) = ctx.json_parse(json_v.as_bytes()) {
                            let _ = ctx_obj.set(k, v);
                        }
                    }
                    let unsafe_ints = if matches!(hook, HookKind::OnRequest | HookKind::OnProvider | HookKind::OnEvent | HookKind::OnResponse) {
                        scan_unsafe_ints(&data_json)
                    } else {
                        HashMap::new()
                    };
                    let arg = match ctx.json_parse(data_json.as_slice()) {
                        Ok(v) => v,
                        Err(e) => return HookOutcome::Failed(format_js_error(&ctx, e)),
                    };

                    guard.arm(limit);
                    let call_res = func.call::<_, Value<'_>>((arg, ctx_obj)).and_then(settle_value);
                    let was_timeout = guard.disarm();

                    if was_timeout {
                        return HookOutcome::TimedOut;
                    }
                    if hook == HookKind::OnRequest
                        && let Some(rej) = reject_slot.borrow_mut().take()
                    {
                        return HookOutcome::Rejected(rej);
                    }
                    let val = match call_res {
                        Ok(v) => v,
                        Err(e) => return HookOutcome::Failed(format_js_error(&ctx, e)),
                    };
                    if val.is_undefined() {
                        return HookOutcome::Unchanged;
                    }
                    if val.is_null() {
                        return HookOutcome::Dropped;
                    }
                    if !val.is_object() {
                        return HookOutcome::Failed("returned neither an object, null nor undefined".into());
                    }
                    match ctx.json_stringify(&val) {
                        Ok(Some(s)) => match s.to_string() {
                            Ok(json_str) => {
                                let out = json_str.into_bytes();
                                if unsafe_ints.is_empty() {
                                    HookOutcome::Replaced(out)
                                } else {
                                    HookOutcome::Replaced(restore_unsafe_ints(&out, &unsafe_ints))
                                }
                            }
                            Err(e) => HookOutcome::Failed(format_js_error(&ctx, e)),
                        },
                        Ok(None) => HookOutcome::Unchanged,
                        Err(e) => HookOutcome::Failed(format_js_error(&ctx, e)),
                    }
                });
                let _ = reply.send(outcome);
            }
            WorkerCmd::EndRequest => {
                req_ctx = None;
                *reject_slot.borrow_mut() = None;
                if rt.memory_usage().memory_used_size > 16 * 1024 * 1024 {
                    rt.run_gc();
                }
            }
            WorkerCmd::CallStrategy { name, pool, seats_json, options_json, limit, reply } => {
                let res = ctx.with(|ctx| -> Result<Vec<usize>, String> {
                    let Some(pf) = compiled.strategies.get(&name) else {
                        return Err(format!("unknown strategy {name:?}"));
                    };
                    let func = pf.clone().restore(&ctx).map_err(|e| format_js_error(&ctx, e))?;
                    let seats_val = ctx.json_parse(seats_json.as_bytes()).map_err(|e| format_js_error(&ctx, e))?;
                    let seats_len = seats_val.as_array().map(|a| a.len()).unwrap_or(0);
                    let opts_val = ctx.json_parse(options_json.as_bytes()).map_err(|e| format_js_error(&ctx, e))?;
                    guard.arm(limit);
                    let call_res = func.call::<_, Value<'_>>((pool, seats_val, opts_val)).and_then(settle_value);
                    let was_timeout = guard.disarm();
                    if was_timeout {
                        return Err("strategy timed out".into());
                    }
                    let val = call_res.map_err(|e| format_js_error(&ctx, e))?;
                    let json_str = ctx
                        .json_stringify(&val)
                        .map_err(|e| format_js_error(&ctx, e))?
                        .and_then(|s| s.to_string().ok())
                        .ok_or_else(|| "strategy did not return a JSON array".to_string())?;
                    let nums: Vec<f64> = serde_json::from_str(&json_str).map_err(|_| format!("strategy returned {json_str}, not an index array"))?;
                    if nums.len() != seats_len {
                        return Err(format!("strategy returned {} items for {seats_len} seats", nums.len()));
                    }
                    let mut out = Vec::with_capacity(seats_len);
                    let mut seen = vec![false; seats_len];
                    for n in nums {
                        if n.fract() != 0.0 || n < 0.0 || (n as usize) >= seats_len || seen[n as usize] {
                            return Err(format!("strategy returned {json_str}, not a permutation of 0..{seats_len}"));
                        }
                        seen[n as usize] = true;
                        out.push(n as usize);
                    }
                    Ok(out)
                });
                let _ = reply.send(res);
            }
            WorkerCmd::CallUsage { row_json, options_json, limit, reply } => {
                let res = ctx.with(|ctx| -> Result<(), String> {
                    let Some(pf) = &compiled.on_usage else {
                        return Ok(());
                    };
                    let func = pf.clone().restore(&ctx).map_err(|e| format_js_error(&ctx, e))?;
                    let row_val = ctx.json_parse(row_json.as_bytes()).map_err(|e| format_js_error(&ctx, e))?;
                    let opts_val = ctx.json_parse(options_json.as_bytes()).map_err(|e| format_js_error(&ctx, e))?;
                    guard.arm(limit);
                    let call_res = func.call::<_, Value<'_>>((row_val, opts_val)).and_then(settle_value);
                    let was_timeout = guard.disarm();
                    if was_timeout {
                        return Err("onUsage timed out".into());
                    }
                    call_res.map(|_| ()).map_err(|e| format_js_error(&ctx, e))
                });
                let _ = reply.send(res);
            }
            WorkerCmd::CallAgentConnect { agent_id, current, opts_json, limit, reply } => {
                let res = ctx.with(|ctx| -> Result<(String, Option<String>), String> {
                    let pf = compiled
                        .agents
                        .get(&agent_id)
                        .and_then(|a| a.connect.as_ref())
                        .ok_or_else(|| format!("agent {agent_id:?} has no connect hook"))?;
                    let func = pf.clone().restore(&ctx).map_err(|e| format_js_error(&ctx, e))?;
                    let opts_val = ctx.json_parse(opts_json.as_bytes()).map_err(|e| format_js_error(&ctx, e))?;
                    guard.arm(limit);
                    let call_res = func.call::<_, Value<'_>>((current, opts_val)).and_then(settle_value);
                    let was_timeout = guard.disarm();
                    if was_timeout {
                        return Err("agent connect timed out".into());
                    }
                    let val = call_res.map_err(|e| format_js_error(&ctx, e))?;
                    if let Some(s) = val.as_string() {
                        Ok((s.to_string().map_err(|e| format_js_error(&ctx, e))?, None))
                    } else if let Some(obj) = val.as_object() {
                        let content: String = obj.get("content").map_err(|_| "connect hook object must contain string `content`".to_string())?;
                        let expected_text: Option<String> = obj.get::<_, Option<String>>("expectedText").ok().flatten();
                        Ok((content, expected_text))
                    } else {
                        Err("connect hook must return a string or { content, expectedText }".into())
                    }
                });
                let _ = reply.send(res);
            }
            WorkerCmd::CallAgentDisconnect { agent_id, current, previous, limit, reply } => {
                let res = ctx.with(|ctx| -> Result<String, String> {
                    let pf = compiled
                        .agents
                        .get(&agent_id)
                        .and_then(|a| a.disconnect.as_ref())
                        .ok_or_else(|| format!("agent {agent_id:?} has no disconnect hook"))?;
                    let func = pf.clone().restore(&ctx).map_err(|e| format_js_error(&ctx, e))?;
                    guard.arm(limit);
                    let call_res = func.call::<_, Value<'_>>((current, previous)).and_then(settle_value);
                    let was_timeout = guard.disarm();
                    if was_timeout {
                        return Err("agent disconnect timed out".into());
                    }
                    let val = call_res.map_err(|e| format_js_error(&ctx, e))?;
                    val.as_string()
                        .ok_or_else(|| "disconnect hook must return a string".to_string())?
                        .to_string()
                        .map_err(|e| format_js_error(&ctx, e))
                });
                let _ = reply.send(res);
            }
            WorkerCmd::CallAgentCheck { agent_id, current, state_json, limit, reply } => {
                let res = ctx.with(|ctx| -> Result<Vec<String>, String> {
                    let pf = compiled
                        .agents
                        .get(&agent_id)
                        .and_then(|a| a.check.as_ref())
                        .ok_or_else(|| format!("agent {agent_id:?} has no check hook"))?;
                    let func = pf.clone().restore(&ctx).map_err(|e| format_js_error(&ctx, e))?;
                    let state_val = ctx.json_parse(state_json.as_bytes()).map_err(|e| format_js_error(&ctx, e))?;
                    guard.arm(limit);
                    let call_res = func.call::<_, Value<'_>>((current, state_val)).and_then(settle_value);
                    let was_timeout = guard.disarm();
                    if was_timeout {
                        return Err("agent check timed out".into());
                    }
                    let val = call_res.map_err(|e| format_js_error(&ctx, e))?;
                    if val.is_undefined() || val.is_null() {
                        return Ok(Vec::new());
                    }
                    let arr = val.into_array().ok_or_else(|| "check hook must return string array or null".to_string())?;
                    Ok(arr.iter::<String>().flatten().collect())
                });
                let _ = reply.send(res);
            }
        }
    }
}
