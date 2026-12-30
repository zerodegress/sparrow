//! Agent-specific format-preserving configuration adapters (Claude Code, Codex, OpenCode).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use toml_edit::{DocumentMut, Item, Table, value as toml_value};

use crate::jsonc;
use crate::state::{WiredRecord, hash_secret, now_unix};
use crate::{AgentKind, AgentStatus, ConnectOptions, WireState, WiringError};

const DEFAULT_API_KEY: &str = "sparrow";
const PROVIDER_ID: &str = "sparrow";

fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

pub fn default_config_path(agent: AgentKind) -> PathBuf {
    match agent {
        AgentKind::Claude => {
            let dir = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home_dir().join(".claude"));
            dir.join("settings.json")
        }
        AgentKind::Codex => {
            let dir = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home_dir().join(".codex"));
            dir.join("config.toml")
        }
        AgentKind::OpenCode => {
            let dir = std::env::var_os("OPENCODE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| {
                std::env::var_os("XDG_CONFIG_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home_dir().join(".config"))
                    .join("opencode")
            });
            for name in ["opencode.jsonc", "opencode.json", "config.json"] {
                let cand = dir.join(name);
                if cand.exists() {
                    return cand;
                }
            }
            dir.join("opencode.json")
        }
        AgentKind::Dsh | AgentKind::DsBot => crate::dsh::default_config_path(agent),
    }
}

pub fn is_installed(agent: AgentKind, path: &Path) -> bool {
    if matches!(agent, AgentKind::Dsh | AgentKind::DsBot) {
        return crate::dsh::is_installed(agent, path);
    }
    if path.exists() || path.parent().is_some_and(|p| p.exists()) {
        return true;
    }
    let bin = match agent {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::OpenCode => "opencode",
        AgentKind::Dsh | AgentKind::DsBot => unreachable!(),
    };
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if dir.join(bin).is_file() {
                return true;
            }
        }
    }
    false
}

/// Normalize gateway URL to origin + optional path prefix, stripping trailing `/` and `/v1`.
pub fn normalize_gateway_root(raw: &str) -> String {
    let s = raw.trim().trim_end_matches('/');
    s.strip_suffix("/v1").unwrap_or(s).trim_end_matches('/').to_string()
}

pub(crate) fn urls_equivalent(a: &str, b: &str) -> bool {
    let norm = |u: &str| u.trim().trim_end_matches('/').replace("://localhost", "://127.0.0.1");
    norm(a) == norm(b)
}

fn read_or_empty(path: &Path) -> Result<(String, bool), WiringError> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok((s, true)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((String::new(), false)),
        Err(e) => Err(WiringError::Io(e)),
    }
}

fn write_config(path: &Path, content: &str) -> Result<(), WiringError> {
    sparrow_core::config::write_atomic_preserving_mode(path, content.as_bytes()).map_err(|e| WiringError::Config(e.to_string()))
}

// ---------------------------------------------------------------------------
// Claude Code (`settings.json` / JSONC)
// ---------------------------------------------------------------------------

pub fn connect_claude(path: &Path, opts: &ConnectOptions, existing: Option<&WiredRecord>) -> Result<WiredRecord, WiringError> {
    let (mut src, existed) = read_or_empty(path)?;
    let root = normalize_gateway_root(&opts.gateway_url);
    let token = opts.api_key.as_deref().filter(|s| !s.is_empty()).unwrap_or(DEFAULT_API_KEY);

    let mut previous = existing.map(|r| r.previous.clone()).unwrap_or_default();
    let mut created_parents = existing.map(|r| r.created_parents.clone()).unwrap_or_default();
    if existing.is_none() && jsonc::get_path(&src, &["env"])?.is_none() {
        created_parents.push("env".into());
    }

    let mut updates: Vec<(Vec<&str>, String, Value, bool)> = vec![
        (vec!["env", "ANTHROPIC_BASE_URL"], "env.ANTHROPIC_BASE_URL".into(), json!(root), false),
        (vec!["env", "ANTHROPIC_AUTH_TOKEN"], "env.ANTHROPIC_AUTH_TOKEN".into(), json!(token), true),
    ];
    if let Some(m) = &opts.model {
        updates.push((vec!["model"], "model".into(), json!(m), false));
    }
    if let Some(m) = &opts.sonnet {
        updates.push((vec!["env", "ANTHROPIC_DEFAULT_SONNET_MODEL"], "env.ANTHROPIC_DEFAULT_SONNET_MODEL".into(), json!(m), false));
    }
    if let Some(m) = &opts.opus {
        updates.push((vec!["env", "ANTHROPIC_DEFAULT_OPUS_MODEL"], "env.ANTHROPIC_DEFAULT_OPUS_MODEL".into(), json!(m), false));
    }
    if let Some(m) = &opts.haiku {
        updates.push((vec!["env", "ANTHROPIC_DEFAULT_HAIKU_MODEL"], "env.ANTHROPIC_DEFAULT_HAIKU_MODEL".into(), json!(m), false));
    }

    let mut expected = BTreeMap::new();
    let mut expected_hashes = BTreeMap::new();
    for (segs, key, val, is_secret) in updates {
        previous.entry(key.clone()).or_insert(jsonc::get_path(&src, &segs)?);
        src = jsonc::set_path(&src, &segs, &val)?;
        if is_secret {
            expected_hashes.insert(key, hash_secret(val.as_str().unwrap_or_default()));
        } else {
            expected.insert(key, val);
        }
    }
    write_config(path, &src)?;
    Ok(WiredRecord {
        agent: AgentKind::Claude.as_str().to_string(),
        config_path: path.to_path_buf(),
        gateway_url: root,
        model: opts.model.clone(),
        expected,
        expected_hashes,
        previous,
        previous_toml_table: None,
        previous_raw_content: None,
        expected_text: None,
        extra_files: BTreeMap::new(),
        created_parents,
        file_existed: existing.map(|r| r.file_existed).unwrap_or(existed),
        wired_at_unix: now_unix(),
    })
}

fn disconnect_json_agent(rec: &WiredRecord) -> Result<(), WiringError> {
    let (mut src, existed) = read_or_empty(&rec.config_path)?;
    if !existed {
        return Ok(());
    }
    for (key, prev) in &rec.previous {
        let segs: Vec<&str> = key.split('.').collect();
        match prev {
            Some(v) => src = jsonc::set_path(&src, &segs, v)?,
            None => {
                let (next, _) = jsonc::del_path(&src, &segs)?;
                src = next;
            }
        }
    }
    // Remove empty parent objects that Sparrow created.
    for parent in &rec.created_parents {
        let segs: Vec<&str> = parent.split('.').collect();
        if let Some(Value::Object(m)) = jsonc::get_path(&src, &segs)?
            && m.is_empty()
        {
            let (next, _) = jsonc::del_path(&src, &segs)?;
            src = next;
        }
    }
    write_config(&rec.config_path, &src)
}

fn status_json_agent(agent: AgentKind, path: &Path, rec: Option<&WiredRecord>) -> AgentStatus {
    let installed = is_installed(agent, path);
    let Some(rec) = rec else {
        return AgentStatus::disconnected_builtin(agent, path.to_path_buf(), installed);
    };
    let mut drift = Vec::new();
    match std::fs::read_to_string(&rec.config_path) {
        Ok(src) => {
            for (k, exp) in &rec.expected {
                let segs: Vec<&str> = k.split('.').collect();
                match jsonc::get_path(&src, &segs) {
                    Ok(Some(actual)) => {
                        let is_url = k.ends_with("BASE_URL") || k.ends_with("baseURL");
                        let matched = if is_url && let (Some(a), Some(b)) = (actual.as_str(), exp.as_str()) {
                            urls_equivalent(a, b)
                        } else {
                            actual == *exp
                        };
                        if !matched {
                            drift.push(format!("{k} changed (expected {exp}, got {actual})"));
                        }
                    }
                    Ok(None) => drift.push(format!("{k} was removed")),
                    Err(e) => drift.push(format!("parse error: {e}")),
                }
            }
            for (k, exp_hash) in &rec.expected_hashes {
                let segs: Vec<&str> = k.split('.').collect();
                match jsonc::get_path(&src, &segs) {
                    Ok(Some(Value::String(actual))) if hash_secret(&actual) == *exp_hash => {}
                    Ok(Some(_)) => drift.push(format!("{k} was modified")),
                    Ok(None) => drift.push(format!("{k} was removed")),
                    Err(e) => drift.push(format!("parse error: {e}")),
                }
            }
        }
        Err(_) => drift.push("config file is missing or unreadable".into()),
    }
    let mut st = AgentStatus::disconnected_builtin(agent, rec.config_path.clone(), installed);
    st.state = if drift.is_empty() { WireState::Connected } else { WireState::Drifted };
    st.gateway_url = Some(rec.gateway_url.clone());
    st.model = rec.model.clone();
    st.drift_reasons = drift;
    st
}

// ---------------------------------------------------------------------------
// OpenCode (`opencode.jsonc` / `opencode.json` / `config.json`)
// ---------------------------------------------------------------------------

pub fn connect_opencode(path: &Path, opts: &ConnectOptions, existing: Option<&WiredRecord>) -> Result<WiredRecord, WiringError> {
    let (mut src, existed) = read_or_empty(path)?;
    let root = normalize_gateway_root(&opts.gateway_url);
    let base_url = format!("{root}/v1");
    let token = opts.api_key.as_deref().filter(|s| !s.is_empty()).unwrap_or(DEFAULT_API_KEY);

    let mut previous = existing.map(|r| r.previous.clone()).unwrap_or_default();
    let mut created_parents = existing.map(|r| r.created_parents.clone()).unwrap_or_default();
    if existing.is_none() && jsonc::get_path(&src, &["provider"])?.is_none() {
        created_parents.push("provider".into());
    }

    let mut models_obj = serde_json::Map::new();
    for m in &opts.available_models {
        let id = m.strip_prefix(&format!("{PROVIDER_ID}/")).unwrap_or(m);
        models_obj.insert(id.to_string(), json!({ "name": id }));
    }
    if let Some(m) = &opts.model {
        let id = m.strip_prefix(&format!("{PROVIDER_ID}/")).unwrap_or(m);
        models_obj.entry(id.to_string()).or_insert_with(|| json!({ "name": id }));
    }
    if let Some(m) = &opts.small_model {
        let id = m.strip_prefix(&format!("{PROVIDER_ID}/")).unwrap_or(m);
        models_obj.entry(id.to_string()).or_insert_with(|| json!({ "name": id }));
    }

    let provider_block = json!({
        "npm": "@ai-sdk/openai-compatible",
        "name": "Sparrow",
        "options": {
            "baseURL": base_url,
            "apiKey": token,
        },
        "models": models_obj,
    });

    previous.entry(format!("provider.{PROVIDER_ID}")).or_insert(jsonc::get_path(&src, &["provider", PROVIDER_ID])?);
    src = jsonc::set_path(&src, &["provider", PROVIDER_ID], &provider_block)?;

    let mut expected = BTreeMap::new();
    let mut expected_hashes = BTreeMap::new();
    expected.insert(format!("provider.{PROVIDER_ID}.options.baseURL"), json!(base_url));
    expected_hashes.insert(format!("provider.{PROVIDER_ID}.options.apiKey"), hash_secret(token));

    if let Some(m) = &opts.model {
        let qualified = if m.starts_with(&format!("{PROVIDER_ID}/")) { m.clone() } else { format!("{PROVIDER_ID}/{m}") };
        previous.entry("model".into()).or_insert(jsonc::get_path(&src, &["model"])?);
        src = jsonc::set_path(&src, &["model"], &json!(qualified))?;
        expected.insert("model".into(), json!(qualified));
    }
    if let Some(m) = &opts.small_model {
        let qualified = if m.starts_with(&format!("{PROVIDER_ID}/")) { m.clone() } else { format!("{PROVIDER_ID}/{m}") };
        previous.entry("small_model".into()).or_insert(jsonc::get_path(&src, &["small_model"])?);
        src = jsonc::set_path(&src, &["small_model"], &json!(qualified))?;
        expected.insert("small_model".into(), json!(qualified));
    }

    write_config(path, &src)?;
    Ok(WiredRecord {
        agent: AgentKind::OpenCode.as_str().to_string(),
        config_path: path.to_path_buf(),
        gateway_url: root,
        model: opts.model.clone(),
        expected,
        expected_hashes,
        previous,
        previous_toml_table: None,
        previous_raw_content: None,
        expected_text: None,
        extra_files: BTreeMap::new(),
        created_parents,
        file_existed: existing.map(|r| r.file_existed).unwrap_or(existed),
        wired_at_unix: now_unix(),
    })
}

// ---------------------------------------------------------------------------
// Codex (`config.toml` via `toml_edit`)
// ---------------------------------------------------------------------------

pub fn connect_codex(path: &Path, opts: &ConnectOptions, existing: Option<&WiredRecord>) -> Result<WiredRecord, WiringError> {
    let (src, existed) = read_or_empty(path)?;
    let mut doc: DocumentMut = src.parse().map_err(|e: toml_edit::TomlError| WiringError::Parse(format!("invalid Codex config.toml: {e}")))?;

    let root = normalize_gateway_root(&opts.gateway_url);
    let base_url = format!("{root}/v1");
    let token = opts.api_key.as_deref().filter(|s| !s.is_empty()).unwrap_or(DEFAULT_API_KEY);

    let mut previous = existing.map(|r| r.previous.clone()).unwrap_or_default();
    let mut previous_toml_table = existing.and_then(|r| r.previous_toml_table.clone());
    let mut created_parents = existing.map(|r| r.created_parents.clone()).unwrap_or_default();

    if existing.is_none() {
        if !doc.contains_key("model_providers") {
            created_parents.push("model_providers".into());
        } else if let Some(Item::Table(mp)) = doc.get("model_providers")
            && let Some(old_tbl) = mp.get(PROVIDER_ID)
        {
            previous_toml_table = Some(old_tbl.to_string());
        }
    }

    previous.entry("model_provider".into()).or_insert_with(|| doc.get("model_provider").and_then(Item::as_str).map(|s| json!(s)));
    doc["model_provider"] = toml_value(PROVIDER_ID);

    let mut expected = BTreeMap::new();
    let mut expected_hashes = BTreeMap::new();
    expected.insert("model_provider".into(), json!(PROVIDER_ID));

    if let Some(m) = &opts.model {
        previous.entry("model".into()).or_insert_with(|| doc.get("model").and_then(Item::as_str).map(|s| json!(s)));
        doc["model"] = toml_value(m.as_str());
        expected.insert("model".into(), json!(m));
    }

    if !doc.contains_key("model_providers") {
        let mut mp = Table::new();
        mp.set_implicit(true);
        doc["model_providers"] = Item::Table(mp);
    }
    if let Some(mp) = doc["model_providers"].as_table_mut() {
        let mut sp = Table::new();
        sp["name"] = toml_value("Sparrow");
        sp["base_url"] = toml_value(base_url.as_str());
        sp["wire_api"] = toml_value("responses");
        sp["experimental_bearer_token"] = toml_value(token);
        mp[PROVIDER_ID] = Item::Table(sp);
    }

    expected.insert(format!("model_providers.{PROVIDER_ID}.base_url"), json!(base_url));
    expected.insert(format!("model_providers.{PROVIDER_ID}.wire_api"), json!("responses"));
    expected_hashes.insert(format!("model_providers.{PROVIDER_ID}.experimental_bearer_token"), hash_secret(token));

    write_config(path, &doc.to_string())?;
    Ok(WiredRecord {
        agent: AgentKind::Codex.as_str().to_string(),
        config_path: path.to_path_buf(),
        gateway_url: root,
        model: opts.model.clone(),
        expected,
        expected_hashes,
        previous,
        previous_toml_table,
        previous_raw_content: None,
        expected_text: None,
        extra_files: BTreeMap::new(),
        created_parents,
        file_existed: existing.map(|r| r.file_existed).unwrap_or(existed),
        wired_at_unix: now_unix(),
    })
}

fn disconnect_codex(rec: &WiredRecord) -> Result<(), WiringError> {
    let (src, existed) = read_or_empty(&rec.config_path)?;
    if !existed {
        return Ok(());
    }
    let mut doc: DocumentMut = src.parse().map_err(|e: toml_edit::TomlError| WiringError::Parse(format!("invalid Codex config.toml: {e}")))?;
    for (key, prev) in &rec.previous {
        match prev {
            Some(Value::String(s)) => doc[key.as_str()] = toml_value(s.as_str()),
            Some(Value::Bool(b)) => doc[key.as_str()] = toml_value(*b),
            Some(Value::Number(n)) if n.is_i64() => doc[key.as_str()] = toml_value(n.as_i64().unwrap_or_default()),
            _ => {
                doc.remove(key);
            }
        }
    }
    if let Some(mp) = doc.get_mut("model_providers").and_then(Item::as_table_mut) {
        if let Some(raw_tbl) = &rec.previous_toml_table {
            if let Ok(parsed) = format!("[{PROVIDER_ID}]\n{raw_tbl}").parse::<DocumentMut>()
                && let Some(item) = parsed.get(PROVIDER_ID)
            {
                mp[PROVIDER_ID] = item.clone();
            } else {
                mp.remove(PROVIDER_ID);
            }
        } else {
            mp.remove(PROVIDER_ID);
        }
        if mp.is_empty() && rec.created_parents.iter().any(|p| p == "model_providers") {
            doc.remove("model_providers");
        }
    }
    write_config(&rec.config_path, &doc.to_string())
}

fn status_codex(path: &Path, rec: Option<&WiredRecord>) -> AgentStatus {
    let installed = is_installed(AgentKind::Codex, path);
    let Some(rec) = rec else {
        return AgentStatus::disconnected_builtin(AgentKind::Codex, path.to_path_buf(), installed);
    };
    let mut drift = Vec::new();
    match std::fs::read_to_string(&rec.config_path) {
        Ok(src) => match src.parse::<DocumentMut>() {
            Ok(doc) => {
                for (k, exp) in &rec.expected {
                    let actual = lookup_toml_str(&doc, k);
                    match (actual, exp.as_str()) {
                        (Some(a), Some(b)) => {
                            let ok = if k.ends_with("base_url") { urls_equivalent(a, b) } else { a == b };
                            if !ok {
                                drift.push(format!("{k} changed (expected {b:?}, got {a:?})"));
                            }
                        }
                        (None, _) => drift.push(format!("{k} was removed")),
                        _ => {}
                    }
                }
                for (k, exp_hash) in &rec.expected_hashes {
                    match lookup_toml_str(&doc, k) {
                        Some(actual) if hash_secret(actual) == *exp_hash => {}
                        Some(_) => drift.push(format!("{k} was modified")),
                        None => drift.push(format!("{k} was removed")),
                    }
                }
            }
            Err(e) => drift.push(format!("parse error: {e}")),
        },
        Err(_) => drift.push("config file is missing or unreadable".into()),
    }
    let mut st = AgentStatus::disconnected_builtin(AgentKind::Codex, rec.config_path.clone(), installed);
    st.state = if drift.is_empty() { WireState::Connected } else { WireState::Drifted };
    st.gateway_url = Some(rec.gateway_url.clone());
    st.model = rec.model.clone();
    st.drift_reasons = drift;
    st
}

fn lookup_toml_str<'a>(doc: &'a DocumentMut, path: &str) -> Option<&'a str> {
    let mut cur: Option<&Item> = None;
    for (i, seg) in path.split('.').enumerate() {
        cur = if i == 0 { doc.get(seg) } else { cur.and_then(|item| item.as_table_like()).and_then(|t| t.get(seg)) };
    }
    cur.and_then(Item::as_str)
}

// ---------------------------------------------------------------------------
// Dispatch helpers
// ---------------------------------------------------------------------------

pub fn connect(agent: AgentKind, path: &Path, opts: &ConnectOptions, existing: Option<&WiredRecord>) -> Result<WiredRecord, WiringError> {
    match agent {
        AgentKind::Claude => connect_claude(path, opts, existing),
        AgentKind::Codex => connect_codex(path, opts, existing),
        AgentKind::OpenCode => connect_opencode(path, opts, existing),
        AgentKind::Dsh | AgentKind::DsBot => crate::dsh::connect(agent, path, opts, existing),
    }
}

pub fn disconnect(rec: &WiredRecord) -> Result<(), WiringError> {
    match rec.agent.as_str() {
        "claude" | "opencode" => disconnect_json_agent(rec),
        "codex" => disconnect_codex(rec),
        "dsh" | "ds-bot" => crate::dsh::disconnect(rec),
        other => Err(WiringError::UnknownAgent(other.to_string())),
    }
}

pub fn status(agent: AgentKind, path: &Path, rec: Option<&WiredRecord>) -> AgentStatus {
    match agent {
        AgentKind::Claude | AgentKind::OpenCode => status_json_agent(agent, path, rec),
        AgentKind::Codex => status_codex(path, rec),
        AgentKind::Dsh | AgentKind::DsBot => crate::dsh::status(agent, path, rec),
    }
}
