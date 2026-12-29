use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use serde_json::{Value, json};
use sparrow_core::{Engine, Strategy, config};
use sparrow_protocol::Protocol;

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

fn parse_protocol(s: &str) -> Result<Protocol, String> {
    serde_json::from_value(json!(s)).map_err(|_| "expected openai_chat | openai_responses | anthropic | gemini".into())
}

fn parse_strategy(s: &str) -> Result<Strategy, String> {
    serde_json::from_value(json!(s)).map_err(|_| "expected order | rotate | weight | usage".into())
}

struct Client {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl Client {
    fn new(cli: &Cli, path: &std::path::Path) -> Result<Self> {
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

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let path = cli.config.clone().unwrap_or_else(config::default_path);
    match &cli.cmd {
        Cmd::Serve { listen } => serve(&path, listen.clone()).await,
        Cmd::Init => {
            let mut cfg = config::load(&path)?;
            if cfg.ensure_defaults() || !path.exists() {
                config::save(&path, &cfg)?;
            }
            println!("{}", path.display());
            Ok(())
        }
        cmd => manage(&cli, &path, cmd).await,
    }
}

async fn serve(path: &std::path::Path, listen: Option<String>) -> Result<()> {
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
    let listen = cfg.server.listen.clone();
    let engine = Arc::new(Engine::new(cfg, Some(path.to_path_buf())));
    sparrow_server::serve(engine, &listen).await
}

async fn manage(cli: &Cli, path: &std::path::Path, cmd: &Cmd) -> Result<()> {
    use reqwest::Method;
    let c = Client::new(cli, path)?;
    match cmd {
        Cmd::Status => print(&c.get("/status").await?),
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
        Cmd::Serve { .. } | Cmd::Init => unreachable!("handled in main"),
    }
    Ok(())
}
