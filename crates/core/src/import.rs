//! Importer for Magpie `providers.json` and `plugins.json`.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::Deserialize;
use serde_json::{Map, Value};
use sparrow_protocol::Protocol;

use crate::CoreError;
use crate::config::{AccountConfig, GroupConfig, GroupMember, PluginConfig, PluginKind, ProviderConfig, Strategy};

#[derive(Debug, Default, Clone)]
pub struct ImportReport {
    pub providers: Vec<ProviderConfig>,
    pub groups: Vec<GroupConfig>,
    pub plugins: Vec<PluginConfig>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct MagpieProvidersFile {
    #[serde(default)]
    providers: Vec<MagpieProvider>,
    #[serde(default)]
    groups: Vec<MagpieGroup>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MagpieProvider {
    id: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    key_name: String,
    #[serde(default)]
    key_weight: u32,
    #[serde(default)]
    keys: Vec<MagpieKey>,
    #[serde(default)]
    chat: String,
    #[serde(default)]
    responses: String,
    #[serde(default)]
    anthropic: String,
    #[serde(default)]
    gemini: String,
    #[serde(rename = "baseAPI", default)]
    base_api: String,
    #[serde(default)]
    models: Vec<String>,
    #[serde(default)]
    routing: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    off: bool,
}

#[derive(Debug, Default, Deserialize)]
struct MagpieKey {
    #[serde(default)]
    name: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    off: bool,
    #[serde(default)]
    weight: u32,
}

#[derive(Debug, Default, Deserialize)]
struct MagpieGroup {
    id: String,
    #[serde(default)]
    members: Vec<String>,
    #[serde(default)]
    routing: String,
}

#[derive(Debug, Default, Deserialize)]
struct MagpiePluginsFile {
    #[serde(default)]
    plugins: Vec<MagpiePluginEntry>,
}

#[derive(Debug, Default, Deserialize)]
struct MagpiePluginEntry {
    spec: String,
    #[serde(default)]
    off: bool,
    #[serde(default)]
    options: Map<String, Value>,
}

fn normalize_anthropic_url(url: &str) -> String {
    let trimmed = url.trim_end_matches('/');
    if trimmed.ends_with("/v1") { trimmed.to_string() } else { format!("{trimmed}/v1") }
}

fn pick_protocol_url(p: &MagpieProvider) -> Option<(Protocol, String)> {
    let try_one = |api: &str| match api {
        "chat" if !p.chat.trim().is_empty() => Some((Protocol::OpenaiChat, p.chat.trim().trim_end_matches('/').to_string())),
        "responses" if !p.responses.trim().is_empty() => {
            Some((Protocol::OpenaiResponses, p.responses.trim().trim_end_matches('/').to_string()))
        }
        "anthropic" if !p.anthropic.trim().is_empty() => Some((Protocol::Anthropic, normalize_anthropic_url(p.anthropic.trim()))),
        "gemini" if !p.gemini.trim().is_empty() => Some((Protocol::Gemini, p.gemini.trim().trim_end_matches('/').to_string())),
        _ => None,
    };
    if !p.base_api.is_empty()
        && let Some(hit) = try_one(&p.base_api)
    {
        return Some(hit);
    }
    for api in ["chat", "responses", "anthropic", "gemini"] {
        if let Some(hit) = try_one(api) {
            return Some(hit);
        }
    }
    None
}

fn map_routing(routing: &str, context: &str, warnings: &mut Vec<String>) -> Strategy {
    let r = routing.trim();
    if r.is_empty() {
        return Strategy::Order;
    }
    match Strategy::from_str(r) {
        Ok(s) => s,
        Err(_) => {
            warnings.push(format!("{context}: unsupported routing strategy {r:?}, defaulting to order"));
            Strategy::Order
        }
    }
}

/// Convert a Magpie `providers.json` document into Sparrow providers and groups.
pub fn import_magpie_providers(json_str: &str) -> Result<ImportReport, CoreError> {
    let file: MagpieProvidersFile = serde_json::from_str(json_str).map_err(|e| CoreError::Config(format!("invalid Magpie providers.json: {e}")))?;
    let mut report = ImportReport::default();
    let mut imported_ids = HashSet::new();

    for p in file.providers {
        if p.id.is_empty() || p.id.contains('/') {
            report.warnings.push(format!("skipped provider with invalid id {:?}", p.id));
            continue;
        }
        let Some((protocol, base_url)) = pick_protocol_url(&p) else {
            report.warnings.push(format!("skipped provider {:?}: no supported upstream URL (chat/responses/anthropic/gemini)", p.id));
            continue;
        };
        let mut accounts = Vec::new();
        let mut used_names = HashSet::new();
        let unique_name = |raw: &str, fallback: String, used: &mut HashSet<String>| -> String {
            let base = if raw.trim().is_empty() { fallback } else { raw.trim().to_string() };
            if used.insert(base.clone()) {
                return base;
            }
            for i in 2.. {
                let cand = format!("{base}-{i}");
                if used.insert(cand.clone()) {
                    return cand;
                }
            }
            base
        };
        if !p.key.is_empty() || p.keys.is_empty() {
            let id = unique_name(&p.key_name, "main".into(), &mut used_names);
            accounts.push(AccountConfig { id, api_key: p.key.clone(), weight: p.key_weight.max(1), enabled: !p.key.is_empty() || p.keys.is_empty() });
        }
        for (i, k) in p.keys.iter().enumerate() {
            let id = unique_name(&k.name, format!("key{}", i + 2), &mut used_names);
            accounts.push(AccountConfig { id, api_key: k.key.clone(), weight: k.weight.max(1), enabled: !k.off });
        }
        let account_strategy = map_routing(&p.routing, &format!("provider {}", p.id), &mut report.warnings);
        imported_ids.insert(p.id.clone());
        report.providers.push(ProviderConfig {
            id: p.id,
            protocol,
            base_url,
            plugin: None,
            models: p.models,
            account_strategy,
            cooldown_secs: 60,
            headers: p.headers,
            enabled: !p.off,
            accounts,
        });
    }

    for g in file.groups {
        if g.id.is_empty() {
            report.warnings.push("skipped group with empty id".into());
            continue;
        }
        let strategy = map_routing(&g.routing, &format!("group {}", g.id), &mut report.warnings);
        let mut members = Vec::new();
        for raw in g.members {
            let Some((provider, rest)) = raw.split_once('/') else {
                report.warnings.push(format!("group {}: skipped malformed member {raw:?}", g.id));
                continue;
            };
            if provider == "group" {
                report.warnings.push(format!("group {}: nested group member {raw:?} is not supported, skipped", g.id));
                continue;
            }
            if !imported_ids.contains(provider) {
                report.warnings.push(format!("group {}: skipped member {raw:?} referencing unimported provider {provider:?}", g.id));
                continue;
            }
            let model = match rest.rsplit_once(':') {
                Some((m, eff)) if matches!(eff, "low" | "medium" | "high" | "minimal" | "xhigh" | "max") => {
                    report.warnings.push(format!("group {}: stripped reasoning suffix :{eff} from member {raw:?}", g.id));
                    m.to_string()
                }
                _ => rest.to_string(),
            };
            members.push(GroupMember { provider: provider.to_string(), model, weight: 1 });
        }
        report.groups.push(GroupConfig { id: g.id, strategy, enabled: true, members });
    }

    Ok(report)
}

fn is_middleware_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    [".middleware.js", ".middleware.mjs", ".gateway.js", ".gateway.mjs"].iter().any(|ext| lower.ends_with(ext))
}

fn short_plugin_id(raw: &str) -> String {
    let base = raw.rsplit('/').next().unwrap_or(raw);
    let mut s = base.to_string();
    for ext in [".mjs", ".cjs", ".js", ".middleware", ".gateway"] {
        if let Some(stripped) = s.strip_suffix(ext) {
            s = stripped.to_string();
        }
    }
    if let Some(stripped) = s.strip_prefix("middleware-") {
        s = stripped.to_string();
    }
    let cleaned: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' }).collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() { "plugin".into() } else { trimmed.to_string() }
}

fn dir_has_middleware(dir: &Path) -> bool {
    let Ok(pkg_text) = std::fs::read_to_string(dir.join("package.json")) else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<Value>(&pkg_text) else {
        return false;
    };
    let mw = v.pointer("/magpie/middleware").and_then(Value::as_str).unwrap_or("");
    let gw = v.pointer("/magpie/gateway").and_then(Value::as_str).unwrap_or("");
    !mw.trim().is_empty() || !gw.trim().is_empty()
}

fn is_provider_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    [".js", ".mjs", ".cjs", ".ts", ".tsx", ".mts"].iter().any(|ext| lower.ends_with(ext))
}

fn dir_has_host_entry(dir: &Path) -> bool {
    if let Ok(pkg_text) = std::fs::read_to_string(dir.join("package.json"))
        && let Ok(v) = serde_json::from_str::<Value>(&pkg_text)
    {
        if v.get("main").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()) {
            return true;
        }
        if v.get("exports").is_some_and(|e| !e.is_null()) {
            return true;
        }
    }
    ["index.ts", "index.tsx", "index.js", "index.mjs", "index.cjs"].iter().any(|f| dir.join(f).is_file())
}

/// Convert a Magpie `plugins.json` document into Sparrow `PluginConfig` entries.
pub fn import_magpie_plugins(json_str: &str, magpie_plugins_dir: Option<&Path>) -> Result<ImportReport, CoreError> {
    let file: MagpiePluginsFile = serde_json::from_str(json_str).map_err(|e| CoreError::Config(format!("invalid Magpie plugins.json: {e}")))?;
    let mut report = ImportReport::default();
    let mut seen_ids = HashSet::new();
    let mut push_unique = |spec: &str, path: String, kind: PluginKind, off: bool, options: Map<String, Value>| {
        let mut id = short_plugin_id(spec);
        if !seen_ids.insert(id.clone()) {
            id = format!("{id}-{}", seen_ids.len() + 1);
        }
        report.plugins.push(PluginConfig { id, path, kind, enabled: !off, options });
    };

    for entry in file.plugins {
        let spec = entry.spec.trim();
        let path_cand = PathBuf::from(spec);
        let is_local = path_cand.is_absolute() || spec.starts_with("./") || spec.starts_with("../");
        if is_local && is_middleware_file(&path_cand) {
            push_unique(spec, spec.to_string(), PluginKind::Middleware, entry.off, entry.options);
            continue;
        }
        if is_local && path_cand.is_file() && is_provider_file(&path_cand) {
            push_unique(spec, spec.to_string(), PluginKind::Provider, entry.off, entry.options);
            continue;
        }
        if is_local && path_cand.is_dir() {
            if dir_has_middleware(&path_cand) {
                let kind = if dir_has_host_entry(&path_cand) { PluginKind::Auto } else { PluginKind::Middleware };
                push_unique(spec, spec.to_string(), kind, entry.off, entry.options);
                continue;
            }
            if dir_has_host_entry(&path_cand) {
                push_unique(spec, spec.to_string(), PluginKind::Provider, entry.off, entry.options);
                continue;
            }
        }
        // Check installed directory inside magpie's plugins/ node_modules cache if provided.
        if let Some(dir) = magpie_plugins_dir {
            let pkg_dir = dir.join("node_modules").join(spec.split('@').find(|s| !s.is_empty()).unwrap_or(spec));
            if pkg_dir.is_dir() {
                if dir_has_middleware(&pkg_dir) {
                    let kind = if dir_has_host_entry(&pkg_dir) { PluginKind::Auto } else { PluginKind::Middleware };
                    push_unique(spec, pkg_dir.display().to_string(), kind, entry.off, entry.options);
                    continue;
                }
                if dir_has_host_entry(&pkg_dir) {
                    push_unique(spec, pkg_dir.display().to_string(), PluginKind::Provider, entry.off, entry.options);
                    continue;
                }
            }
        }
        report.warnings.push(format!("skipped plugin {spec:?}: install the package locally with bun or pass a local path"));
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_providers_and_groups() {
        let json = r#"{
            "providers": [
                {
                    "id": "anth",
                    "key": "sk-ant-1",
                    "keyName": "primary",
                    "keyWeight": 2,
                    "keys": [
                        { "name": "backup", "key": "sk-ant-2", "off": false, "weight": 1 },
                        { "name": "paused", "key": "sk-ant-3", "off": true }
                    ],
                    "anthropic": "https://api.anthropic.com",
                    "baseAPI": "anthropic",
                    "models": ["claude-sonnet-4-5"],
                    "routing": "rotate"
                },
                {
                    "id": "oa",
                    "key": "sk-oa-1",
                    "chat": "https://api.openai.com/v1/",
                    "models": ["gpt-4.1"],
                    "routing": "my-plug/smart"
                },
                {
                    "id": "empty",
                    "key": "sk-none"
                }
            ],
            "groups": [
                {
                    "id": "smart",
                    "routing": "weight",
                    "members": ["anth/claude-sonnet-4-5:high", "oa/gpt-4.1", "missing/foo"]
                }
            ]
        }"#;
        let r = import_magpie_providers(json).expect("import");
        assert_eq!(r.providers.len(), 2);
        assert_eq!(r.providers[0].protocol, Protocol::Anthropic);
        assert_eq!(r.providers[0].base_url, "https://api.anthropic.com/v1");
        assert_eq!(r.providers[0].accounts.len(), 3);
        assert_eq!(r.providers[0].accounts[0].id, "primary");
        assert_eq!(r.providers[0].accounts[0].weight, 2);
        assert!(!r.providers[0].accounts[2].enabled);
        assert_eq!(r.providers[1].account_strategy, Strategy::Custom("my-plug/smart".into()));
        assert_eq!(r.groups.len(), 1);
        assert_eq!(r.groups[0].strategy, Strategy::Weight);
        assert_eq!(r.groups[0].members.len(), 2);
        assert_eq!(r.groups[0].members[0].model, "claude-sonnet-4-5");
        assert!(r.warnings.iter().any(|w| w.contains("empty")));
        assert!(r.warnings.iter().any(|w| w.contains(":high")));
        assert!(r.warnings.iter().any(|w| w.contains("missing/foo")));
    }

    #[test]
    fn imports_middleware_plugins() {
        let json = r#"{
            "plugins": [
                { "spec": "/opt/plugins/param-override.middleware.js", "off": false, "options": { "temp": 0.2 } },
                { "spec": "opencode-gemini-auth" }
            ]
        }"#;
        let r = import_magpie_plugins(json, None).expect("import");
        assert_eq!(r.plugins.len(), 1);
        assert_eq!(r.plugins[0].id, "param-override");
        assert!(r.plugins[0].enabled);
        assert_eq!(r.plugins[0].options["temp"], serde_json::json!(0.2));
        assert_eq!(r.warnings.len(), 1);
        assert!(r.warnings[0].contains("install the package locally"));
    }
}
