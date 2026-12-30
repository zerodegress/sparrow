use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use serde_json::{Map, Value, json};
use sparrow_core::{Engine, PluginKind, Strategy, config, import};
use sparrow_protocol::Protocol;
use sparrow_wiring::{AgentKind, ConnectOptions, WiringManager};

#[derive(Parser)]
#[command(name = "sparrow", version, about = "Lightweight LLM gateway and agent model manager")]
struct Cli {
    /// Config file (default: $SPARROW_CONFIG or ~/.config/sparrow/config.toml)
    #[arg(long, global = true, env = "SPARROW_CONFIG")]
    config: Option<PathBuf>,
    #[command(flatten)]
    remote: Remote,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args)]
struct Remote {
    /// Management API base URL (default: derived from config listen address)
    #[arg(long, global = true, env = "SPARROW_URL")]
    url: Option<String>,
    /// Admin bearer token (default: read from config)
    #[arg(long, global = true, env = "SPARROW_TOKEN", hide_env_values = true)]
    token: Option<String>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the gateway daemon (headless)
    Serve {
        #[arg(long, env = "SPARROW_LISTEN")]
        listen: Option<String>,
        /// Optional Unix domain socket path for local Management API access
        #[arg(long, env = "SPARROW_UDS")]
        uds: Option<String>,
    },
    /// Probe connectivity to a model or routing group
    Test {
        model: String,
        #[arg(long, default_value = "Reply with ok.")]
        prompt: String,
    },
    /// Show daemon status
    Status,
    /// Print the config file path, creating a default config if missing
    Init,
    /// Manage providers
    #[command(subcommand, alias = "providers")]
    Provider(ProviderCmd),
    /// Manage routing groups
    #[command(subcommand, alias = "groups")]
    Group(GroupCmd),
    /// Account runtime state
    #[command(subcommand, alias = "accounts")]
    Account(AccountCmd),
    /// Manage JS middleware & routing strategy plugins
    #[command(subcommand, alias = "plugins")]
    Plugin(PluginCmd),
    /// Wire local agents (Claude Code, Codex, OpenCode) to a Sparrow gateway
    #[command(subcommand, alias = "wiring")]
    Wire(WireCmd),
    /// Import configuration from other tools (e.g. Magpie)
    #[command(subcommand)]
    Import(ImportCmd),
    /// List resolvable model names
    Models,
    /// Show the candidate plan for a model name
    Route { model: String },
    /// Re-read the config file in the daemon
    Reload,
}

#[derive(Subcommand)]
enum ProviderCmd {
    List,
    Show {
        id: String,
    },
    Add {
        id: String,
        #[arg(long, value_parser = parse_protocol)]
        protocol: Protocol,
        #[arg(long)]
        base_url: String,
        /// Model ids served (repeatable)
        #[arg(long = "model")]
        models: Vec<String>,
        /// API keys, one account each (repeatable; `name=key` to name the account)
        #[arg(long = "key")]
        keys: Vec<String>,
        #[arg(long, value_parser = parse_strategy, default_value = "order")]
        strategy: Strategy,
        #[arg(long, default_value_t = 60)]
        cooldown: u64,
    },
    Rm {
        id: String,
    },
}

#[derive(Subcommand)]
enum GroupCmd {
    List,
    Show {
        id: String,
    },
    /// e.g. `sparrow group add smart --member anthropic/claude-sonnet-4-5 --member openai/gpt-4.1*3`
    Add {
        id: String,
        #[arg(long, value_parser = parse_strategy, default_value = "order")]
        strategy: Strategy,
        /// `provider/model[*weight]` (repeatable, in priority order)
        #[arg(long = "member", required = true)]
        members: Vec<String>,
    },
    Rm {
        id: String,
    },
}

#[derive(Subcommand)]
enum AccountCmd {
    List,
    /// Clear cooldown of an account
    Reset { provider: String, account: String },
}

#[derive(Subcommand)]
enum PluginCmd {
    List,
    Add {
        path: String,
        #[arg(long)]
        id: Option<String>,
        #[arg(long, value_parser = parse_plugin_kind, default_value = "auto")]
        kind: PluginKind,
        /// Plugin option as `key=value` (repeatable; values parsed as JSON when valid)
        #[arg(long = "option")]
        options: Vec<String>,
    },
    Enable {
        id: String,
    },
    Disable {
        id: String,
    },
    Rm {
        id: String,
    },
    Strategies,
    /// Show lazy Bun sidecar status (never spawns Bun)
    Sidecar,
    /// Discover OpenCode providers via the Bun sidecar (optionally syncing to config)
    Providers {
        #[arg(long)]
        sync: bool,
    },
    /// Save an API key credential for a sidecar plugin provider
    Auth {
        provider: String,
        #[arg(long)]
        key: String,
        #[arg(long, default_value = "default")]
        account: String,
    },
}

#[derive(Subcommand)]
enum WireCmd {
    Status {
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        path: Option<PathBuf>,
    },
    Connect {
        agent: String,
        /// Gateway URL (local or remote/container; defaults to local config listen address)
        #[arg(long)]
        gateway: Option<String>,
        #[arg(long)]
        key: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        small_model: Option<String>,
        #[arg(long)]
        sonnet: Option<String>,
        #[arg(long)]
        opus: Option<String>,
        #[arg(long)]
        haiku: Option<String>,
        #[arg(long)]
        path: Option<PathBuf>,
    },
    Disconnect {
        agent: String,
        #[arg(long)]
        path: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum ImportCmd {
    Magpie {
        #[arg(long)]
        providers: Option<PathBuf>,
        #[arg(long)]
        plugins: Option<PathBuf>,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        overwrite: bool,
    },
}

fn parse_protocol(s: &str) -> Result<Protocol, String> {
    serde_json::from_value(json!(s)).map_err(|_| "expected openai_chat | openai_responses | anthropic | gemini".into())
}

fn parse_strategy(s: &str) -> Result<Strategy, String> {
    Strategy::from_str(s)
}

fn parse_plugin_kind(s: &str) -> Result<PluginKind, String> {
    serde_json::from_value(json!(s)).map_err(|_| "expected auto | middleware | provider".into())
}

fn derive_plugin_id(path: &str) -> String {
    let base = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("plugin");
    let mut s = base.to_string();
    for ext in [".mjs", ".cjs", ".js", ".middleware", ".gateway", ".agent"] {
        if let Some(st) = s.strip_suffix(ext) {
            s = st.to_string();
        }
    }
    let cleaned: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' }).collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() { "plugin".into() } else { trimmed.to_string() }
}

fn parse_options(raw: &[String]) -> Result<Map<String, Value>> {
    let mut out = Map::new();
    for item in raw {
        let Some((k, v)) = item.split_once('=') else {
            bail!("option must be key=value, got {item:?}");
        };
        let parsed = serde_json::from_str::<Value>(v).unwrap_or_else(|_| Value::String(v.to_string()));
        out.insert(k.trim().to_string(), parsed);
    }
    Ok(out)
}

struct Client {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl Client {
    fn new(cli: &Cli, path: &Path) -> Result<Self> {
        let cfg = config::load(path).unwrap_or_default();
        let base = cli.remote.url.clone().unwrap_or_else(|| {
            let listen = cfg.server.listen.replace("0.0.0.0", "127.0.0.1");
            format!("http://{listen}")
        });
        let token = cli.remote.token.clone().unwrap_or(cfg.server.admin_token);
        Ok(Client { http: reqwest::Client::new(), base: base.trim_end_matches('/').to_string(), token })
    }

    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value> {
        let mut req = self.http.request(method, format!("{}/api/v1{path}", self.base)).bearer_auth(&self.token);
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp = req.send().await.with_context(|| format!("cannot reach sparrow daemon at {} (is `sparrow serve` running?)", self.base))?;
        let status = resp.status();
        let v: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            bail!("{status}: {}", v.get("error").and_then(Value::as_str).unwrap_or("request failed"));
        }
        Ok(v)
    }

    async fn get(&self, path: &str) -> Result<Value> {
        self.call(reqwest::Method::GET, path, None).await
    }
}

fn print(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

fn table(rows: Vec<Vec<String>>) {
    let n = rows.first().map(Vec::len).unwrap_or(0);
    let widths: Vec<usize> = (0..n).map(|i| rows.iter().map(|r| r.get(i).map(|c| c.chars().count()).unwrap_or(0)).max().unwrap_or(0)).collect();
    for r in rows {
        let line: Vec<String> = r.iter().enumerate().map(|(i, c)| format!("{c:<w$}", w = widths[i])).collect();
        println!("{}", line.join("  ").trim_end());
    }
}

fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "-".into(),
        other => other.to_string(),
    }
}

fn magpie_config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("magpie")
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let path = cli.config.clone().unwrap_or_else(config::default_path);
    match &cli.cmd {
        Cmd::Serve { listen, uds } => serve(&path, listen.clone(), uds.clone()).await,
        Cmd::Init => {
            let mut cfg = config::load(&path)?;
            if cfg.ensure_defaults() || !path.exists() {
                config::save(&path, &cfg)?;
            }
            println!("{}", path.display());
            Ok(())
        }
        Cmd::Wire(w) => handle_wire(&cli, &path, w).await,
        Cmd::Import(imp) => handle_import(&cli, &path, imp).await,
        cmd => manage(&cli, &path, cmd).await,
    }
}

async fn serve(path: &Path, listen: Option<String>, uds: Option<String>) -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "sparrow=info,sparrow_server=info".into()))
        .init();
    let mut cfg = config::load(path).with_context(|| format!("loading {}", path.display()))?;
    if cfg.ensure_defaults() {
        config::save(path, &cfg)?;
        tracing::info!("generated admin token in {}", path.display());
    }
    if let Some(l) = listen {
        cfg.server.listen = l;
    }
    if let Some(u) = uds {
        cfg.server.uds_path = Some(u);
    }
    let listen = cfg.server.listen.clone();
    let engine = Arc::new(Engine::new(cfg, Some(path.to_path_buf())));
    sparrow_server::serve(engine, &listen).await
}

async fn handle_wire(cli: &Cli, cfg_path: &Path, cmd: &WireCmd) -> Result<()> {
    let manifest_path = cfg_path.parent().map(|p| p.join("wiring.json")).unwrap_or_else(|| PathBuf::from("wiring.json"));
    let mgr = WiringManager::with_manifest_path(manifest_path);
    let cfg = config::load(cfg_path).unwrap_or_default();
    let plugins = sparrow_plugin_runtime::PluginManager::new(cfg_path.parent().map(Path::to_path_buf));
    plugins.reload(&cfg.plugins);
    let custom_specs = plugins.custom_agents();

    match cmd {
        WireCmd::Status { agent, path } => {
            let statuses = if let Some(name) = agent {
                if let Ok(kind) = AgentKind::from_str(name) {
                    vec![mgr.status(kind, path.as_deref())?]
                } else if let Some(spec) = plugins.find_custom_agent(name) {
                    vec![mgr.status_custom(&spec, path.as_deref(), Some(&plugins))?]
                } else {
                    bail!("unknown agent: {name}");
                }
            } else {
                mgr.status_all_with_custom(&custom_specs, Some(&plugins))?
            };
            let mut rows = vec![vec![
                "AGENT".into(),
                "NAME".into(),
                "INSTALLED".into(),
                "STATE".into(),
                "GATEWAY".into(),
                "MODEL".into(),
                "PATH".into(),
                "DRIFT".into(),
            ]];
            for st in statuses {
                rows.push(vec![
                    st.agent,
                    st.name,
                    if st.installed { "yes" } else { "no" }.into(),
                    st.state.to_string(),
                    st.gateway_url.unwrap_or_else(|| "-".into()),
                    st.model.unwrap_or_else(|| "-".into()),
                    st.config_path.display().to_string(),
                    if st.drift_reasons.is_empty() { "-".into() } else { st.drift_reasons.join("; ") },
                ]);
            }
            table(rows);
        }
        WireCmd::Connect { agent, gateway, key, model, small_model, sonnet, opus, haiku, path } => {
            let gw_url = gateway.clone().unwrap_or_else(|| {
                let listen = cfg.server.listen.replace("0.0.0.0", "127.0.0.1");
                format!("http://{listen}")
            });
            let api_key = key.clone().or_else(|| if gateway.is_none() { cfg.server.api_keys.first().cloned() } else { None });
            let mut available_models = sparrow_core::Router::models(&cfg);
            if let Ok(client) = Client::new(cli, cfg_path)
                && let Ok(v) = client.get("/models").await
                && let Some(arr) = v.as_array()
            {
                available_models = arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
            }
            let opts = ConnectOptions {
                gateway_url: gw_url,
                api_key,
                model: model.clone(),
                small_model: small_model.clone(),
                sonnet: sonnet.clone(),
                opus: opus.clone(),
                haiku: haiku.clone(),
                available_models,
                config_path: path.clone(),
            };
            let st = if let Ok(kind) = AgentKind::from_str(agent) {
                mgr.connect(kind, &opts)?
            } else if let Some(spec) = plugins.find_custom_agent(agent) {
                mgr.connect_custom(&spec, &opts, Some(&plugins))?
            } else {
                bail!("unknown agent: {agent}");
            };
            println!("connected {} -> {} ({})", st.agent, st.gateway_url.unwrap_or_default(), st.config_path.display());
        }
        WireCmd::Disconnect { agent, path } => {
            let st = if let Ok(kind) = AgentKind::from_str(agent) {
                mgr.disconnect(kind, path.as_deref())?
            } else if let Some(spec) = plugins.find_custom_agent(agent) {
                mgr.disconnect_custom(&spec, path.as_deref(), Some(&plugins))?
            } else {
                bail!("unknown agent: {agent}");
            };
            println!("disconnected {} ({})", st.agent, st.config_path.display());
        }
    }
    Ok(())
}

async fn discover_plugin_providers(
    plugins: &[sparrow_core::PluginConfig],
    staged_auth_json: Option<&str>,
    warnings: &mut Vec<String>,
) -> Vec<sparrow_core::ProviderConfig> {
    let provider_plugins: Vec<sparrow_core::PluginConfig> = plugins
        .iter()
        .filter(|p| p.enabled && sparrow_plugin_runtime::discovery::classify(p).has_provider())
        .cloned()
        .collect();
    if provider_plugins.is_empty() {
        return Vec::new();
    }

    let tmp_dir = std::env::temp_dir().join(format!("sparrow-import-sidecar-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    let _ = std::fs::create_dir_all(&tmp_dir);
    if let Some(auth_json) = staged_auth_json {
        let _ = config::write_atomic(&tmp_dir.join("plugin-auth.json"), auth_json.as_bytes());
    }

    let sidecar = sparrow_plugin_runtime::SidecarManager::new(Some(tmp_dir.clone()));
    sidecar.configure(provider_plugins.clone());
    let res = sidecar.list_providers().await;
    sidecar.shutdown().await;
    let _ = std::fs::remove_dir_all(&tmp_dir);

    match res {
        Ok(list) => list
            .into_iter()
            .filter(|sp| !sp.id.is_empty() && !sp.id.contains('/'))
            .map(|sp| {
                let protocol = match sp.protocol.as_str() {
                    "openai_responses" | "responses" => Protocol::OpenaiResponses,
                    "anthropic" => Protocol::Anthropic,
                    "gemini" => Protocol::Gemini,
                    _ => Protocol::OpenaiChat,
                };
                let accounts = if sp.accounts.is_empty() {
                    vec![sparrow_core::AccountConfig { id: "default".into(), api_key: String::new(), weight: 1, enabled: true }]
                } else {
                    sp.accounts
                        .into_iter()
                        .map(|a| sparrow_core::AccountConfig { id: a.id, api_key: String::new(), weight: 1, enabled: true })
                        .collect()
                };
                sparrow_core::ProviderConfig {
                    id: sp.id.clone(),
                    protocol,
                    base_url: sp.base_url,
                    plugin: Some(sp.id),
                    models: sp.models,
                    account_strategy: Strategy::Order,
                    cooldown_secs: 60,
                    headers: Default::default(),
                    enabled: true,
                    accounts,
                }
            })
            .collect(),
        Err(e) => {
            warnings.push(format!("sidecar plugin provider discovery failed ({e}); using static package metadata fallback"));
            import::static_plugin_providers(&provider_plugins)
        }
    }
}

async fn handle_import(cli: &Cli, cfg_path: &Path, cmd: &ImportCmd) -> Result<()> {
    let ImportCmd::Magpie { providers, plugins, dry_run, overwrite } = cmd;
    let magpie_dir = magpie_config_dir();
    let prov_path = providers.clone().unwrap_or_else(|| magpie_dir.join("providers.json"));
    let plug_path = plugins.clone().unwrap_or_else(|| magpie_dir.join("plugins.json"));
    let magpie_auth_path = plug_path.parent().unwrap_or(&magpie_dir).join("plugin-auth.json");
    let sparrow_auth_path = cfg_path.parent().map(|p| p.join("plugin-auth.json"));

    let mut cfg = config::load(cfg_path)?;
    let mut warnings = Vec::new();
    let mut added_providers = 0usize;
    let mut added_groups = 0usize;
    let mut added_plugins = 0usize;
    let mut added_auth = 0usize;
    let mut merged_auth_json: Option<String> = None;

    // 1. Import plugins first so plugin-backed providers can be discovered.
    if plug_path.exists() {
        let text = std::fs::read_to_string(&plug_path).with_context(|| format!("reading {}", plug_path.display()))?;
        let plug_dir = plug_path.parent().map(|p| p.join("plugins"));
        let report = import::import_magpie_plugins(&text, plug_dir.as_deref())?;
        warnings.extend(report.warnings);
        for pl in report.plugins {
            if let Some(slot) = cfg.plugins.iter_mut().find(|x| x.id == pl.id) {
                if *overwrite {
                    *slot = pl;
                    added_plugins += 1;
                } else {
                    warnings.push(format!("skipped existing plugin {:?} (use --overwrite to replace)", pl.id));
                }
            } else {
                cfg.plugins.push(pl);
                added_plugins += 1;
            }
        }
    } else if plugins.is_some() {
        bail!("plugins file not found: {}", plug_path.display());
    }

    // 2. Stage merged plugin-auth.json (never mutating files on --dry-run).
    if magpie_auth_path.exists() {
        let magpie_auth_text =
            std::fs::read_to_string(&magpie_auth_path).with_context(|| format!("reading {}", magpie_auth_path.display()))?;
        let existing_auth_text = sparrow_auth_path
            .as_deref()
            .filter(|p| p.exists())
            .map(std::fs::read_to_string)
            .transpose()
            .context("reading existing plugin-auth.json")?;
        let (merged, count) = import::merge_plugin_auth(&magpie_auth_text, existing_auth_text.as_deref(), *overwrite)?;
        added_auth = count;
        merged_auth_json = Some(merged);
    }

    // 3. Lazily discover plugin-backed providers (never spawns Bun when none exist).
    let discovered_plugin_providers = discover_plugin_providers(&cfg.plugins, merged_auth_json.as_deref(), &mut warnings).await;

    // 4. Import providers & groups, merging plugin providers and flattening nested groups.
    let existing_ids: std::collections::HashSet<String> = cfg.providers.iter().map(|p| p.id.clone()).collect();
    if prov_path.exists() {
        let text = std::fs::read_to_string(&prov_path).with_context(|| format!("reading {}", prov_path.display()))?;
        let report = import::import_magpie_providers_with_plugins(&text, &discovered_plugin_providers, &existing_ids)?;
        warnings.extend(report.warnings);
        for p in report.providers {
            if let Some(slot) = cfg.providers.iter_mut().find(|x| x.id == p.id) {
                if *overwrite {
                    *slot = p;
                    added_providers += 1;
                } else {
                    warnings.push(format!("skipped existing provider {:?} (use --overwrite to replace)", p.id));
                }
            } else {
                cfg.providers.push(p);
                added_providers += 1;
            }
        }
        for g in report.groups {
            if let Some(slot) = cfg.groups.iter_mut().find(|x| x.id == g.id) {
                if *overwrite {
                    *slot = g;
                    added_groups += 1;
                } else {
                    warnings.push(format!("skipped existing group {:?} (use --overwrite to replace)", g.id));
                }
            } else {
                cfg.groups.push(g);
                added_groups += 1;
            }
        }
    } else if providers.is_some() {
        bail!("providers file not found: {}", prov_path.display());
    } else {
        for p in discovered_plugin_providers {
            if let Some(slot) = cfg.providers.iter_mut().find(|x| x.id == p.id) {
                if *overwrite {
                    *slot = p;
                    added_providers += 1;
                } else {
                    warnings.push(format!("skipped existing provider {:?} (use --overwrite to replace)", p.id));
                }
            } else {
                cfg.providers.push(p);
                added_providers += 1;
            }
        }
    }

    if added_auth > 0 {
        println!("imported: {added_providers} providers, {added_groups} groups, {added_plugins} plugins, {added_auth} plugin credentials");
    } else {
        println!("imported: {added_providers} providers, {added_groups} groups, {added_plugins} plugins");
    }
    for w in &warnings {
        println!("warning: {w}");
    }
    if !dry_run {
        if added_auth > 0
            && let (Some(auth_path), Some(auth_json)) = (&sparrow_auth_path, &merged_auth_json)
        {
            config::write_atomic(auth_path, auth_json.as_bytes())?;
            println!("saved credentials to {}", auth_path.display());
        }
        cfg.ensure_defaults();
        config::save(cfg_path, &cfg)?;
        println!("saved to {}", cfg_path.display());
        if let Ok(client) = Client::new(cli, cfg_path)
            && client.call(reqwest::Method::POST, "/config/reload", None).await.is_ok()
        {
            println!("reloaded running daemon");
        }
    }
    Ok(())
}

async fn manage(cli: &Cli, path: &Path, cmd: &Cmd) -> Result<()> {
    use reqwest::Method;
    let c = Client::new(cli, path)?;
    match cmd {
        Cmd::Status => print(&c.get("/status").await?),
        Cmd::Test { model, prompt } => {
            print(&c.call(Method::POST, "/test", Some(json!({"model": model, "prompt": prompt}))).await?);
        }
        Cmd::Models => {
            for m in c.get("/models").await?.as_array().into_iter().flatten() {
                println!("{}", s(m));
            }
        }
        Cmd::Route { model } => {
            let v = c.get(&format!("/route/{model}")).await?;
            let mut rows = vec![vec!["#".into(), "PROVIDER".into(), "ACCOUNT".into(), "MODEL".into(), "PROTOCOL".into()]];
            for (i, r) in v.as_array().into_iter().flatten().enumerate() {
                rows.push(vec![(i + 1).to_string(), s(&r["provider"]), s(&r["account"]), s(&r["model"]), s(&r["protocol"])]);
            }
            table(rows);
        }
        Cmd::Reload => print(&c.call(Method::POST, "/config/reload", None).await?),
        Cmd::Provider(p) => match p {
            ProviderCmd::List => {
                let v = c.get("/providers").await?;
                let mut rows = vec![vec!["ID".into(), "PROTOCOL".into(), "BASE URL".into(), "ACCOUNTS".into(), "MODELS".into()]];
                for p in v.as_array().into_iter().flatten() {
                    let models: Vec<String> = p["models"].as_array().into_iter().flatten().map(s).collect();
                    rows.push(vec![
                        s(&p["id"]),
                        s(&p["protocol"]),
                        s(&p["base_url"]),
                        p["accounts"].as_array().map(Vec::len).unwrap_or(0).to_string(),
                        models.join(","),
                    ]);
                }
                table(rows);
            }
            ProviderCmd::Show { id } => print(&c.get(&format!("/providers/{id}")).await?),
            ProviderCmd::Add { id, protocol, base_url, models, keys, strategy, cooldown } => {
                let accounts: Vec<Value> = keys
                    .iter()
                    .enumerate()
                    .map(|(i, k)| match k.split_once('=') {
                        Some((name, key)) if !name.is_empty() && !name.contains(' ') => json!({"id": name, "api_key": key}),
                        _ => json!({"id": format!("key{}", i + 1), "api_key": k}),
                    })
                    .collect();
                let accounts = if accounts.is_empty() { vec![json!({"id":"default","api_key":""})] } else { accounts };
                let body = json!({"id": id, "protocol": protocol, "base_url": base_url, "models": models,
                    "account_strategy": strategy, "cooldown_secs": cooldown, "accounts": accounts});
                print(&c.call(Method::POST, "/providers", Some(body)).await?);
            }
            ProviderCmd::Rm { id } => print(&c.call(Method::DELETE, &format!("/providers/{id}"), None).await?),
        },
        Cmd::Group(g) => match g {
            GroupCmd::List => {
                let v = c.get("/groups").await?;
                let mut rows = vec![vec!["MODEL".into(), "STRATEGY".into(), "MEMBERS".into()]];
                for g in v.as_array().into_iter().flatten() {
                    let members: Vec<String> = g["members"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|m| format!("{}/{}{}", s(&m["provider"]), s(&m["model"]), if m["weight"] == 1 { String::new() } else { format!("*{}", m["weight"]) }))
                        .collect();
                    rows.push(vec![format!("group/{}", s(&g["id"])), s(&g["strategy"]), members.join(" > ")]);
                }
                table(rows);
            }
            GroupCmd::Show { id } => print(&c.get(&format!("/groups/{id}")).await?),
            GroupCmd::Add { id, strategy, members } => {
                let mut ms = Vec::new();
                for m in members {
                    let (pm, weight) = match m.rsplit_once('*') {
                        Some((pm, w)) => (pm, w.parse::<u32>().context("weight must be an integer")?),
                        None => (m.as_str(), 1),
                    };
                    let Some((provider, model)) = pm.split_once('/') else { bail!("member must be provider/model, got {m}") };
                    ms.push(json!({"provider": provider, "model": model, "weight": weight}));
                }
                print(&c.call(Method::POST, "/groups", Some(json!({"id": id, "strategy": strategy, "members": ms}))).await?);
            }
            GroupCmd::Rm { id } => print(&c.call(Method::DELETE, &format!("/groups/{id}"), None).await?),
        },
        Cmd::Account(a) => match a {
            AccountCmd::List => {
                let v = c.get("/accounts").await?;
                let mut rows = vec![vec!["PROVIDER".into(), "ACCOUNT".into(), "STATUS".into(), "COOLDOWN".into(), "REQ".into(), "FAIL".into(), "LAST ERROR".into()]];
                for a in v.as_array().into_iter().flatten() {
                    rows.push(vec![
                        s(&a["provider"]),
                        s(&a["account"]),
                        s(&a["status"]),
                        format!("{}s", a["cooldown_remaining_secs"]),
                        s(&a["requests"]),
                        s(&a["failures"]),
                        s(&a["last_error"]).chars().take(60).collect(),
                    ]);
                }
                table(rows);
            }
            AccountCmd::Reset { provider, account } => {
                print(&c.call(Method::POST, &format!("/accounts/{provider}/{account}/reset"), None).await?)
            }
        },
        Cmd::Plugin(p) => match p {
            PluginCmd::List => {
                let v = c.get("/plugins").await?;
                let mut rows = vec![vec!["ID".into(), "ENABLED".into(), "HOOKS".into(), "STRATEGIES".into(), "AGENTS".into(), "CALLS".into(), "AVG_US".into(), "FAIL".into(), "ERROR".into()]];
                for pl in v.as_array().into_iter().flatten() {
                    let hooks: Vec<String> = pl["hooks"].as_array().into_iter().flatten().map(s).collect();
                    let strats: Vec<String> = pl["strategies"].as_array().into_iter().flatten().map(s).collect();
                    let agents: Vec<String> = pl["agents"].as_array().into_iter().flatten().map(s).collect();
                    let err = pl.get("error").or_else(|| pl.get("last_error")).filter(|e| !e.is_null()).map(s).unwrap_or_else(|| "-".into());
                    rows.push(vec![
                        s(&pl["id"]),
                        if pl["enabled"] == json!(true) { "yes" } else { "no" }.into(),
                        if hooks.is_empty() { "-".into() } else { hooks.join(",") },
                        if strats.is_empty() { "-".into() } else { strats.join(",") },
                        if agents.is_empty() { "-".into() } else { agents.join(",") },
                        s(&pl["calls"]),
                        format!("{:.1}", pl["avg_micros"].as_f64().unwrap_or(0.0)),
                        s(&pl["failures"]),
                        err.chars().take(60).collect(),
                    ]);
                }
                table(rows);
            }
            PluginCmd::Add { path, id, kind, options } => {
                let id = id.clone().unwrap_or_else(|| derive_plugin_id(path));
                let opts = parse_options(options)?;
                let abs = std::fs::canonicalize(path).map(|p| p.display().to_string()).unwrap_or_else(|_| path.clone());
                print(&c.call(Method::POST, "/plugins", Some(json!({"id": id, "path": abs, "kind": kind, "enabled": true, "options": opts}))).await?);
            }
            PluginCmd::Enable { id } | PluginCmd::Disable { id } => {
                let enable = matches!(p, PluginCmd::Enable { .. });
                let cfg_v = c.get("/config").await?;
                let Some(mut entry) = cfg_v["plugins"].as_array().and_then(|a| a.iter().find(|x| x["id"] == *id)).cloned() else {
                    bail!("plugin {id} not found");
                };
                entry["enabled"] = json!(enable);
                print(&c.call(Method::PUT, &format!("/plugins/{id}"), Some(entry)).await?);
            }
            PluginCmd::Rm { id } => print(&c.call(Method::DELETE, &format!("/plugins/{id}"), None).await?),
            PluginCmd::Strategies => {
                let v = c.get("/strategies").await?;
                let mut rows = vec![vec!["ID".into(), "NAME".into(), "PLUGIN".into()]];
                for st in v.as_array().into_iter().flatten() {
                    rows.push(vec![s(&st["id"]), s(&st["name"]), s(&st["plugin"])]);
                }
                table(rows);
            }
            PluginCmd::Sidecar => print(&c.get("/sidecar").await?),
            PluginCmd::Providers { sync } => {
                print(&c.call(Method::POST, "/sidecar/providers", Some(json!({"sync": sync}))).await?);
            }
            PluginCmd::Auth { provider, key, account } => {
                print(&c.call(Method::POST, "/sidecar/auth/apikey", Some(json!({"provider": provider, "key": key, "account": account}))).await?);
            }
        },
        Cmd::Serve { .. } | Cmd::Init | Cmd::Wire(_) | Cmd::Import(_) => unreachable!("handled in main"),
    }
    Ok(())
}
