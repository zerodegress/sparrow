//! Plugin-defined custom agent wiring (declarative `json`/`jsonc`/`toml`/`env`
//! field mappings + sandboxed pure-string JS transform hooks for `text`/YAML).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use toml_edit::{DocumentMut, Item, Table, value as toml_value};

use crate::agents::{normalize_gateway_root, urls_equivalent};
use crate::dsh::{del_env_value, get_env_value, set_env_value};
use crate::jsonc;
use crate::state::{WiredRecord, hash_secret, now_unix};
use crate::{AgentStatus, ConnectOptions, WireState, WiringError};

const DEFAULT_API_KEY: &str = "sparrow";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CustomAgentFormat {
    Json,
    Jsonc,
    Toml,
    Env,
    Text,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAgentFields {
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAgentSpec {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub glyph: Option<String>,
    pub plugin: String,
    pub config_path: String,
    #[serde(default)]
    pub binary: Option<String>,
    pub format: CustomAgentFormat,
    #[serde(default = "default_url_suffix")]
    pub base_url_suffix: String,
    #[serde(default)]
    pub fields: Option<CustomAgentFields>,
    #[serde(default)]
    pub has_connect_hook: bool,
    #[serde(default)]
    pub has_disconnect_hook: bool,
    #[serde(default)]
    pub has_check_hook: bool,
}

fn default_url_suffix() -> String {
    "/v1".into()
}

/// Pure string transformation hooks implemented by `rquickjs` agent plugins.
/// Plugins never receive filesystem access; Rust performs all atomic file I/O.
pub trait CustomAgentHooks: Send + Sync {
    fn connect(&self, agent_id: &str, current: &str, opts_json: &str) -> Result<(String, Option<String>), String>;
    fn disconnect(&self, agent_id: &str, current: &str, previous: Option<&str>) -> Result<String, String>;
    fn check(&self, agent_id: &str, current: &str, state_json: &str) -> Result<Vec<String>, String>;
}

pub fn expand_path(raw: &str) -> PathBuf {
    let mut s = raw.trim().to_string();
    if let Some(rest) = s.strip_prefix("~/") {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        s = format!("{home}/{rest}");
    }
    // Simple `$VAR` / `${VAR}` substitution.
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() {
            if chars[i + 1] == '{'
                && let Some(end) = chars[i + 2..].iter().position(|&c| c == '}')
            {
                let var: String = chars[i + 2..i + 2 + end].iter().collect();
                out.push_str(&std::env::var(&var).unwrap_or_default());
                i += end + 3;
                continue;
            }
            let start = i + 1;
            let mut end = start;
            while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
                end += 1;
            }
            if end > start {
                let var: String = chars[start..end].iter().collect();
                out.push_str(&std::env::var(&var).unwrap_or_default());
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    PathBuf::from(out)
}

pub fn resolve_config_path(spec: &CustomAgentSpec) -> PathBuf {
    expand_path(&spec.config_path)
}

fn is_installed(spec: &CustomAgentSpec, path: &Path) -> bool {
    if path.exists() || path.parent().is_some_and(|p| p.exists()) {
        return true;
    }
    if let Some(bin) = &spec.binary
        && !bin.is_empty()
        && let Some(paths) = std::env::var_os("PATH")
    {
        for dir in std::env::split_paths(&paths) {
            if dir.join(bin).is_file() {
                return true;
            }
        }
    }
    false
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

fn toml_get_value(doc: &DocumentMut, path: &str) -> Option<Value> {
    let mut cur: Option<&Item> = None;
    for (i, seg) in path.split('.').enumerate() {
        cur = if i == 0 {
            doc.get(seg)
        } else {
            cur.and_then(|item| item.as_table_like()).and_then(|t| t.get(seg))
        };
    }
    let item = cur?;
    if let Some(s) = item.as_str() {
        Some(json!(s))
    } else if let Some(b) = item.as_bool() {
        Some(json!(b))
    } else if let Some(n) = item.as_integer() {
        Some(json!(n))
    } else {
        item.as_float().map(|f| json!(f))
    }
}

fn toml_set_value(doc: &mut DocumentMut, path: &str, val: &Value) {
    let segs: Vec<&str> = path.split('.').collect();
    if segs.is_empty() {
        return;
    }
    let mut tbl = doc.as_table_mut();
    for seg in &segs[..segs.len() - 1] {
        if !tbl.contains_key(seg) {
            let mut sub = Table::new();
            sub.set_implicit(true);
            tbl.insert(seg, Item::Table(sub));
        }
        if let Some(next) = tbl.get_mut(seg).and_then(Item::as_table_mut) {
            tbl = next;
        } else {
            return;
        }
    }
    let last = segs[segs.len() - 1];
    let item = match val {
        Value::String(s) => toml_value(s.as_str()),
        Value::Bool(b) => toml_value(*b),
        Value::Number(n) if n.is_i64() => toml_value(n.as_i64().unwrap_or_default()),
        Value::Number(n) => toml_value(n.as_f64().unwrap_or_default()),
        other => toml_value(other.to_string()),
    };
    tbl.insert(last, item);
}

fn toml_del_value(doc: &mut DocumentMut, path: &str) {
    let segs: Vec<&str> = path.split('.').collect();
    if segs.is_empty() {
        return;
    }
    if segs.len() == 1 {
        doc.remove(segs[0]);
        return;
    }
    let mut tbl = doc.as_table_mut();
    for seg in &segs[..segs.len() - 1] {
        if let Some(next) = tbl.get_mut(seg).and_then(Item::as_table_mut) {
            tbl = next;
        } else {
            return;
        }
    }
    tbl.remove(segs[segs.len() - 1]);
}

pub fn connect(
    spec: &CustomAgentSpec,
    path: &Path,
    opts: &ConnectOptions,
    existing: Option<&WiredRecord>,
    hooks: Option<&dyn CustomAgentHooks>,
) -> Result<WiredRecord, WiringError> {
    let (mut src, existed) = read_or_empty(path)?;
    let root = normalize_gateway_root(&opts.gateway_url);
    let suffix = spec.base_url_suffix.trim();
    let base_url = if suffix.is_empty() { root.clone() } else { format!("{root}{suffix}") };
    let token = opts.api_key.as_deref().filter(|s| !s.is_empty()).unwrap_or(DEFAULT_API_KEY);

    // Pure JS transform hook mode (text / YAML / INI).
    if spec.format == CustomAgentFormat::Text || (spec.fields.is_none() && spec.has_connect_hook) {
        let Some(hooks) = hooks else {
            return Err(WiringError::Config(format!("agent {} requires plugin JS runtime hooks", spec.id)));
        };
        let opts_json = json!({
            "gatewayUrl": root,
            "baseUrl": base_url,
            "apiKey": token,
            "model": opts.model,
            "availableModels": opts.available_models,
        })
        .to_string();
        let (next, expected_text) = hooks
            .connect(&spec.id, &src, &opts_json)
            .map_err(|e| WiringError::Config(format!("agent plugin {} connect failed: {e}", spec.id)))?;
        let previous_raw_content = existing
            .and_then(|r| r.previous_raw_content.clone())
            .or_else(|| if existed { Some(src.clone()) } else { None });
        write_config(path, &next)?;
        return Ok(WiredRecord {
            agent: spec.id.clone(),
            config_path: path.to_path_buf(),
            gateway_url: root,
            model: opts.model.clone(),
            expected: BTreeMap::new(),
            expected_hashes: BTreeMap::new(),
            previous: BTreeMap::new(),
            previous_toml_table: None,
            previous_raw_content,
            expected_text,
            extra_files: BTreeMap::new(),
            created_parents: Vec::new(),
            file_existed: existing.map(|r| r.file_existed).unwrap_or(existed),
            wired_at_unix: now_unix(),
        });
    }

    let Some(fields) = &spec.fields else {
        return Err(WiringError::Config(format!("agent {} declares neither fields nor connect hook", spec.id)));
    };

    let mut updates: Vec<(String, Value, bool)> = Vec::new();
    if let Some(p) = &fields.base_url {
        updates.push((p.clone(), json!(base_url), false));
    }
    if let Some(p) = &fields.api_key {
        updates.push((p.clone(), json!(token), true));
    }
    if let Some(p) = &fields.model
        && let Some(m) = &opts.model
    {
        updates.push((p.clone(), json!(m), false));
    }
    for (k, v) in &fields.extra {
        updates.push((k.clone(), v.clone(), false));
    }

    let mut previous = existing.map(|r| r.previous.clone()).unwrap_or_default();
    let mut created_parents = existing.map(|r| r.created_parents.clone()).unwrap_or_default();
    let mut expected = BTreeMap::new();
    let mut expected_hashes = BTreeMap::new();

    match spec.format {
        CustomAgentFormat::Json | CustomAgentFormat::Jsonc => {
            for (field, val, is_secret) in updates {
                let segs: Vec<&str> = field.split('.').collect();
                for len in 1..segs.len() {
                    let parent = segs[..len].join(".");
                    if existing.is_none()
                        && !created_parents.contains(&parent)
                        && jsonc::get_path(&src, &segs[..len])?.is_none()
                    {
                        created_parents.push(parent);
                    }
                }
                previous.entry(field.clone()).or_insert(jsonc::get_path(&src, &segs)?);
                src = jsonc::set_path(&src, &segs, &val)?;
                if is_secret {
                    expected_hashes.insert(field, hash_secret(val.as_str().unwrap_or_default()));
                } else {
                    expected.insert(field, val);
                }
            }
            write_config(path, &src)?;
        }
        CustomAgentFormat::Toml => {
            let mut doc: DocumentMut = src.parse().map_err(|e: toml_edit::TomlError| WiringError::Parse(format!("invalid TOML: {e}")))?;
            for (field, val, is_secret) in updates {
                previous.entry(field.clone()).or_insert_with(|| toml_get_value(&doc, &field));
                toml_set_value(&mut doc, &field, &val);
                if is_secret {
                    expected_hashes.insert(field, hash_secret(val.as_str().unwrap_or_default()));
                } else {
                    expected.insert(field, val);
                }
            }
            write_config(path, &doc.to_string())?;
        }
        CustomAgentFormat::Env => {
            for (field, val, is_secret) in updates {
                let val_str = match &val {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                previous.entry(field.clone()).or_insert_with(|| get_env_value(&src, &field).map(|s| json!(s)));
                src = set_env_value(&src, &field, &val_str);
                if is_secret {
                    expected_hashes.insert(field, hash_secret(&val_str));
                } else {
                    expected.insert(field, json!(val_str));
                }
            }
            write_config(path, &src)?;
        }
        CustomAgentFormat::Text => unreachable!("handled above"),
    }

    Ok(WiredRecord {
        agent: spec.id.clone(),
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

pub fn disconnect(
    spec: &CustomAgentSpec,
    rec: &WiredRecord,
    hooks: Option<&dyn CustomAgentHooks>,
) -> Result<(), WiringError> {
    let (mut src, existed) = read_or_empty(&rec.config_path)?;
    if !existed {
        return Ok(());
    }

    if spec.format == CustomAgentFormat::Text || (spec.fields.is_none() && spec.has_disconnect_hook) {
        if let Some(hooks) = hooks
            && spec.has_disconnect_hook
        {
            let next = hooks
                .disconnect(&spec.id, &src, rec.previous_raw_content.as_deref())
                .map_err(|e| WiringError::Config(format!("agent plugin {} disconnect failed: {e}", spec.id)))?;
            write_config(&rec.config_path, &next)?;
        } else if let Some(prev) = &rec.previous_raw_content {
            write_config(&rec.config_path, prev)?;
        }
        return Ok(());
    }

    match spec.format {
        CustomAgentFormat::Json | CustomAgentFormat::Jsonc => {
            for (field, prev) in &rec.previous {
                let segs: Vec<&str> = field.split('.').collect();
                match prev {
                    Some(v) => src = jsonc::set_path(&src, &segs, v)?,
                    None => {
                        let (next, _) = jsonc::del_path(&src, &segs)?;
                        src = next;
                    }
                }
            }
            for parent in rec.created_parents.iter().rev() {
                let segs: Vec<&str> = parent.split('.').collect();
                if let Some(Value::Object(m)) = jsonc::get_path(&src, &segs)?
                    && m.is_empty()
                {
                    let (next, _) = jsonc::del_path(&src, &segs)?;
                    src = next;
                }
            }
            write_config(&rec.config_path, &src)?;
        }
        CustomAgentFormat::Toml => {
            let mut doc: DocumentMut = src.parse().map_err(|e: toml_edit::TomlError| WiringError::Parse(format!("invalid TOML: {e}")))?;
            for (field, prev) in &rec.previous {
                match prev {
                    Some(v) => toml_set_value(&mut doc, field, v),
                    None => toml_del_value(&mut doc, field),
                }
            }
            write_config(&rec.config_path, &doc.to_string())?;
        }
        CustomAgentFormat::Env => {
            for (field, prev) in &rec.previous {
                src = match prev.as_ref().and_then(Value::as_str) {
                    Some(v) => set_env_value(&src, field, v),
                    None => del_env_value(&src, field),
                };
            }
            write_config(&rec.config_path, &src)?;
        }
        CustomAgentFormat::Text => unreachable!(),
    }
    Ok(())
}

pub fn status(
    spec: &CustomAgentSpec,
    path: &Path,
    rec: Option<&WiredRecord>,
    hooks: Option<&dyn CustomAgentHooks>,
) -> AgentStatus {
    let installed = is_installed(spec, path);
    let base = AgentStatus {
        agent: spec.id.clone(),
        name: spec.name.clone(),
        description: spec.description.clone(),
        color: spec.color.clone(),
        glyph: spec.glyph.clone(),
        plugin: Some(spec.plugin.clone()),
        config_path: rec.map(|r| r.config_path.clone()).unwrap_or_else(|| path.to_path_buf()),
        installed,
        state: WireState::Disconnected,
        gateway_url: None,
        model: None,
        drift_reasons: Vec::new(),
    };
    let Some(rec) = rec else {
        return base;
    };

    let mut drift = Vec::new();
    match std::fs::read_to_string(&rec.config_path) {
        Ok(src) => {
            if spec.format == CustomAgentFormat::Text || spec.fields.is_none() {
                if let Some(hooks) = hooks
                    && spec.has_check_hook
                {
                    let state_json = json!({
                        "gatewayUrl": rec.gateway_url,
                        "model": rec.model,
                        "expectedText": rec.expected_text,
                    })
                    .to_string();
                    match hooks.check(&spec.id, &src, &state_json) {
                        Ok(reasons) => drift.extend(reasons),
                        Err(e) => drift.push(format!("check hook error: {e}")),
                    }
                } else if let Some(exp) = &rec.expected_text
                    && !exp.is_empty()
                    && !src.contains(exp.as_str())
                {
                    drift.push("expected configuration marker missing".into());
                }
            } else {
                match spec.format {
                    CustomAgentFormat::Json | CustomAgentFormat::Jsonc => {
                        for (k, exp) in &rec.expected {
                            let segs: Vec<&str> = k.split('.').collect();
                            match jsonc::get_path(&src, &segs) {
                                Ok(Some(actual)) => {
                                    let is_url = k.to_ascii_lowercase().contains("url");
                                    let ok = if is_url && let (Some(a), Some(b)) = (actual.as_str(), exp.as_str()) {
                                        urls_equivalent(a, b)
                                    } else {
                                        actual == *exp
                                    };
                                    if !ok {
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
                    CustomAgentFormat::Toml => match src.parse::<DocumentMut>() {
                        Ok(doc) => {
                            for (k, exp) in &rec.expected {
                                match toml_get_value(&doc, k) {
                                    Some(actual) => {
                                        let is_url = k.to_ascii_lowercase().contains("url");
                                        let ok = if is_url && let (Some(a), Some(b)) = (actual.as_str(), exp.as_str()) {
                                            urls_equivalent(a, b)
                                        } else {
                                            actual == *exp
                                        };
                                        if !ok {
                                            drift.push(format!("{k} changed (expected {exp}, got {actual})"));
                                        }
                                    }
                                    None => drift.push(format!("{k} was removed")),
                                }
                            }
                            for (k, exp_hash) in &rec.expected_hashes {
                                match toml_get_value(&doc, k).and_then(|v| v.as_str().map(str::to_string)) {
                                    Some(actual) if hash_secret(&actual) == *exp_hash => {}
                                    Some(_) => drift.push(format!("{k} was modified")),
                                    None => drift.push(format!("{k} was removed")),
                                }
                            }
                        }
                        Err(e) => drift.push(format!("parse error: {e}")),
                    },
                    CustomAgentFormat::Env => {
                        for (k, exp) in &rec.expected {
                            match (get_env_value(&src, k), exp.as_str()) {
                                (Some(a), Some(b)) => {
                                    let is_url = k.to_ascii_lowercase().contains("url");
                                    let ok = if is_url { urls_equivalent(&a, b) } else { a == b };
                                    if !ok {
                                        drift.push(format!("{k} changed (expected {b}, got {a})"));
                                    }
                                }
                                (None, _) => drift.push(format!("{k} was removed")),
                                _ => {}
                            }
                        }
                        for (k, exp_hash) in &rec.expected_hashes {
                            match get_env_value(&src, k) {
                                Some(actual) if hash_secret(&actual) == *exp_hash => {}
                                Some(_) => drift.push(format!("{k} was modified")),
                                None => drift.push(format!("{k} was removed")),
                            }
                        }
                    }
                    CustomAgentFormat::Text => {}
                }
            }
        }
        Err(_) => drift.push("config file is missing or unreadable".into()),
    }

    AgentStatus {
        state: if drift.is_empty() { WireState::Connected } else { WireState::Drifted },
        gateway_url: Some(rec.gateway_url.clone()),
        model: rec.model.clone(),
        drift_reasons: drift,
        ..base
    }
}
