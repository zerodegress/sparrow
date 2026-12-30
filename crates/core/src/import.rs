//! Importer for Magpie `providers.json`, `plugins.json`, and `plugin-auth.json`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Deserializer};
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

fn de_null_or_default<'de, D, T>(de: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(de)?.unwrap_or_default())
}

fn de_null_string_vec<'de, D>(de: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let opt = Option::<Vec<Option<String>>>::deserialize(de)?;
    Ok(opt.into_iter().flatten().flatten().collect())
}

fn de_null_string_map<'de, D>(de: D) -> Result<BTreeMap<String, String>, D::Error>
where
    D: Deserializer<'de>,
{
    let opt = Option::<BTreeMap<String, Option<String>>>::deserialize(de)?;
    Ok(opt.into_iter().flatten().filter_map(|(k, v)| v.map(|val| (k, val))).collect())
}

fn de_null_i64_map<'de, D>(de: D) -> Result<BTreeMap<String, i64>, D::Error>
where
    D: Deserializer<'de>,
{
    let opt = Option::<BTreeMap<String, Option<i64>>>::deserialize(de)?;
    Ok(opt.into_iter().flatten().filter_map(|(k, v)| v.map(|val| (k, val))).collect())
}

fn strip_utf8_bom(s: &str) -> &str {
    s.strip_prefix('\u{feff}').unwrap_or(s)
}

fn strip_nulls(value: Value) -> Option<Value> {
    match value {
        Value::Null => None,
        Value::Array(arr) => Some(Value::Array(arr.into_iter().filter_map(strip_nulls).collect())),
        Value::Object(map) => Some(Value::Object(strip_nulls_map(map))),
        other => Some(other),
    }
}

fn strip_nulls_map(map: Map<String, Value>) -> Map<String, Value> {
    map.into_iter().filter_map(|(k, v)| strip_nulls(v).map(|cleaned| (k, cleaned))).collect()
}

fn clamp_weight(w: i64) -> u32 {
    if w <= 0 { 1 } else { w.min(u32::MAX as i64) as u32 }
}

fn strip_effort_suffix(raw: &str) -> (&str, Option<&str>) {
    match raw.rsplit_once(':') {
        Some((base, eff)) if matches!(eff, "low" | "medium" | "high" | "minimal" | "xhigh" | "max") => (base, Some(eff)),
        _ => (raw, None),
    }
}

fn clean_models(models: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    models
        .into_iter()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty() && seen.insert(m.clone()))
        .collect()
}

#[derive(Debug, Default, Deserialize)]
struct MagpieProvidersFile {
    #[serde(default, deserialize_with = "de_null_or_default")]
    providers: Vec<MagpieProvider>,
    #[serde(default, deserialize_with = "de_null_or_default")]
    groups: Vec<MagpieGroup>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MagpieProvider {
    #[serde(default, deserialize_with = "de_null_or_default")]
    id: String,
    #[serde(default, deserialize_with = "de_null_or_default")]
    key: String,
    #[serde(default, deserialize_with = "de_null_or_default")]
    key_name: String,
    #[serde(default, deserialize_with = "de_null_or_default")]
    key_weight: i64,
    #[serde(default, deserialize_with = "de_null_or_default")]
    keys: Vec<MagpieKey>,
    #[serde(default, deserialize_with = "de_null_or_default")]
    chat: String,
    #[serde(default, deserialize_with = "de_null_or_default")]
    responses: String,
    #[serde(default, deserialize_with = "de_null_or_default")]
    anthropic: String,
    #[serde(default, deserialize_with = "de_null_or_default")]
    gemini: String,
    #[serde(rename = "baseAPI", default, deserialize_with = "de_null_or_default")]
    base_api: String,
    #[serde(default, deserialize_with = "de_null_string_vec")]
    models: Vec<String>,
    #[serde(default, deserialize_with = "de_null_or_default")]
    routing: String,
    #[serde(default, deserialize_with = "de_null_string_map")]
    headers: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "de_null_or_default")]
    off: bool,
    #[serde(default, deserialize_with = "de_null_or_default")]
    hidden: bool,
}

#[derive(Debug, Default, Deserialize)]
struct MagpieKey {
    #[serde(default, deserialize_with = "de_null_or_default")]
    name: String,
    #[serde(default, deserialize_with = "de_null_or_default")]
    key: String,
    #[serde(default, deserialize_with = "de_null_or_default")]
    off: bool,
    #[serde(default, deserialize_with = "de_null_or_default")]
    weight: i64,
}

#[derive(Debug, Default, Deserialize)]
struct MagpieGroup {
    #[serde(default, deserialize_with = "de_null_or_default")]
    id: String,
    #[serde(default, deserialize_with = "de_null_string_vec")]
    members: Vec<String>,
    #[serde(rename = "match", default, deserialize_with = "de_null_string_vec")]
    match_patterns: Vec<String>,
    #[serde(default, deserialize_with = "de_null_string_vec")]
    off: Vec<String>,
    #[serde(default, deserialize_with = "de_null_i64_map")]
    weights: BTreeMap<String, i64>,
    #[serde(default, deserialize_with = "de_null_or_default")]
    routing: String,
}

#[derive(Debug, Default, Deserialize)]
struct MagpiePluginsFile {
    #[serde(default, deserialize_with = "de_null_or_default")]
    plugins: Vec<MagpiePluginEntry>,
}

#[derive(Debug, Default, Deserialize)]
struct MagpiePluginEntry {
    #[serde(default, deserialize_with = "de_null_or_default")]
    spec: String,
    #[serde(default, deserialize_with = "de_null_or_default")]
    off: bool,
    #[serde(default, deserialize_with = "de_null_or_default")]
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
    import_magpie_providers_with_plugins(json_str, &[], &HashSet::new())
}

#[allow(clippy::too_many_arguments)]
fn expand_group_members(
    root_group_id: &str,
    group: &MagpieGroup,
    parent_weight: u32,
    raw_groups: &HashMap<&str, &MagpieGroup>,
    all_known_ids: &HashSet<String>,
    visiting: &mut HashSet<String>,
    out: &mut Vec<GroupMember>,
    seen_pairs: &mut HashSet<(String, String)>,
    warnings: &mut Vec<String>,
) {
    let off_set: HashSet<&str> = group.off.iter().map(String::as_str).collect();
    for raw in &group.members {
        if off_set.contains(raw.as_str()) {
            warnings.push(format!("group {root_group_id}: skipped paused member {raw:?}"));
            continue;
        }
        let Some((provider, rest)) = raw.split_once('/') else {
            warnings.push(format!("group {root_group_id}: skipped malformed member {raw:?}"));
            continue;
        };
        let member_weight = group.weights.get(raw).copied().map(clamp_weight).unwrap_or(1);
        let eff_weight = parent_weight.saturating_mul(member_weight).max(1);
        if provider == "group" {
            let (child_id, eff) = strip_effort_suffix(rest);
            if let Some(eff) = eff {
                warnings.push(format!("group {root_group_id}: stripped reasoning suffix :{eff} from nested group {raw:?}"));
            }
            if visiting.contains(child_id) {
                warnings.push(format!("group {root_group_id}: detected cycle referencing nested group {raw:?}, skipped"));
                continue;
            }
            let Some(child_group) = raw_groups.get(child_id).copied() else {
                warnings.push(format!("group {root_group_id}: skipped unknown nested group {raw:?}"));
                continue;
            };
            visiting.insert(child_id.to_string());
            expand_group_members(root_group_id, child_group, eff_weight, raw_groups, all_known_ids, visiting, out, seen_pairs, warnings);
            visiting.remove(child_id);
            continue;
        }
        if !all_known_ids.contains(provider) {
            warnings.push(format!("group {root_group_id}: skipped member {raw:?} referencing unimported provider {provider:?}"));
            continue;
        }
        let (model, eff) = strip_effort_suffix(rest);
        if let Some(eff) = eff {
            warnings.push(format!("group {root_group_id}: stripped reasoning suffix :{eff} from member {raw:?}"));
        }
        let key = (provider.to_string(), model.to_string());
        if seen_pairs.insert(key.clone()) {
            out.push(GroupMember { provider: key.0, model: key.1, weight: eff_weight });
        }
    }
}

/// Convert a Magpie `providers.json` document into Sparrow providers and groups,
/// merging plugin-backed providers discovered from installed OpenCode/Magpie
/// plugins and recursively flattening nested routing groups.
pub fn import_magpie_providers_with_plugins(
    json_str: &str,
    plugin_providers: &[ProviderConfig],
    existing_provider_ids: &HashSet<String>,
) -> Result<ImportReport, CoreError> {
    let file: MagpieProvidersFile =
        serde_json::from_str(strip_utf8_bom(json_str)).map_err(|e| CoreError::Config(format!("invalid Magpie providers.json: {e}")))?;
    let mut report = ImportReport::default();
    let mut known_ids = HashSet::new();
    let mut consumed_plugin_ids = HashSet::new();
    let plugin_by_id: HashMap<&str, &ProviderConfig> = plugin_providers.iter().map(|p| (p.id.as_str(), p)).collect();

    for p in file.providers {
        if p.id.is_empty() || p.id.contains('/') {
            report.warnings.push(format!("skipped provider with invalid id {:?}", p.id));
            continue;
        }
        if p.hidden {
            report.warnings.push(format!("skipped hidden provider {:?}", p.id));
            continue;
        }
        if known_ids.contains(&p.id) {
            report.warnings.push(format!("skipped duplicate provider {:?}", p.id));
            continue;
        }
        if let Some(plug) = plugin_by_id.get(p.id.as_str()) {
            let mut merged = (*plug).clone();
            let models = clean_models(p.models);
            if !models.is_empty() {
                merged.models = models;
            }
            if !p.routing.trim().is_empty() {
                merged.account_strategy = map_routing(&p.routing, &format!("provider {}", p.id), &mut report.warnings);
            }
            for (k, v) in p.headers {
                merged.headers.insert(k, v);
            }
            merged.enabled = !p.off;
            consumed_plugin_ids.insert(merged.id.clone());
            known_ids.insert(merged.id.clone());
            report.providers.push(merged);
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
            accounts.push(AccountConfig {
                id,
                api_key: p.key.clone(),
                weight: clamp_weight(p.key_weight),
                enabled: !p.key.is_empty() || p.keys.is_empty(),
            });
        }
        for (i, k) in p.keys.iter().enumerate() {
            let id = unique_name(&k.name, format!("key{}", i + 2), &mut used_names);
            accounts.push(AccountConfig { id, api_key: k.key.clone(), weight: clamp_weight(k.weight), enabled: !k.off });
        }
        let models = clean_models(p.models);
        let account_strategy = map_routing(&p.routing, &format!("provider {}", p.id), &mut report.warnings);
        known_ids.insert(p.id.clone());
        report.providers.push(ProviderConfig {
            id: p.id,
            protocol,
            base_url,
            plugin: None,
            models,
            account_strategy,
            cooldown_secs: 60,
            headers: p.headers,
            enabled: !p.off,
            accounts,
        });
    }

    for plug in plugin_providers {
        if !consumed_plugin_ids.contains(&plug.id) && known_ids.insert(plug.id.clone()) {
            report.providers.push(plug.clone());
        }
    }

    let mut all_known_ids = known_ids;
    all_known_ids.extend(existing_provider_ids.iter().cloned());

    let mut ordered_groups = Vec::new();
    let mut seen_group_ids = HashSet::new();
    for g in &file.groups {
        if g.id.is_empty() || g.id.contains('/') {
            report.warnings.push(format!("skipped group with invalid id {:?}", g.id));
            continue;
        }
        if !seen_group_ids.insert(g.id.clone()) {
            report.warnings.push(format!("skipped duplicate group {:?}", g.id));
            continue;
        }
        ordered_groups.push(g);
    }
    let raw_groups: HashMap<&str, &MagpieGroup> = ordered_groups.iter().map(|g| (g.id.as_str(), *g)).collect();

    for g in ordered_groups {
        let strategy = map_routing(&g.routing, &format!("group {}", g.id), &mut report.warnings);
        let mut members = Vec::new();
        let mut seen_pairs = HashSet::new();
        let mut visiting = HashSet::new();
        visiting.insert(g.id.clone());
        expand_group_members(&g.id, g, 1, &raw_groups, &all_known_ids, &mut visiting, &mut members, &mut seen_pairs, &mut report.warnings);
        if members.is_empty() {
            if !g.match_patterns.is_empty() {
                report.warnings.push(format!(
                    "skipped group {:?}: no static importable members (dynamic match patterns {:?} are not expanded)",
                    g.id, g.match_patterns
                ));
            } else {
                report.warnings.push(format!("skipped group {:?}: no importable members", g.id));
            }
            continue;
        }
        report.groups.push(GroupConfig { id: g.id.clone(), strategy, enabled: true, members });
    }

    Ok(report)
}

/// Merge Magpie's `plugin-auth.json` into Sparrow's `plugin-auth.json`,
/// preserving existing keys unless `overwrite` is true.
pub fn merge_plugin_auth(magpie_auth_json: &str, existing_sparrow_auth_json: Option<&str>, overwrite: bool) -> Result<(String, usize), CoreError> {
    let magpie_val: Value =
        serde_json::from_str(strip_utf8_bom(magpie_auth_json)).map_err(|e| CoreError::Config(format!("invalid Magpie plugin-auth.json: {e}")))?;
    let magpie_map = match magpie_val {
        Value::Object(m) => m,
        Value::Null => Map::new(),
        _ => return Err(CoreError::Config("invalid Magpie plugin-auth.json: expected JSON object".into())),
    };
    let mut target_map = match existing_sparrow_auth_json.map(strip_utf8_bom).map(str::trim) {
        Some(s) if !s.is_empty() => {
            let existing_val: Value =
                serde_json::from_str(s).map_err(|e| CoreError::Config(format!("invalid Sparrow plugin-auth.json: {e}")))?;
            match existing_val {
                Value::Object(m) => m,
                Value::Null => Map::new(),
                _ => return Err(CoreError::Config("invalid Sparrow plugin-auth.json: expected JSON object".into())),
            }
        }
        _ => Map::new(),
    };

    let mut merged = 0usize;
    for (k, v) in magpie_map {
        if overwrite || !target_map.contains_key(&k) {
            target_map.insert(k, v);
            merged += 1;
        }
    }
    let out = serde_json::to_string_pretty(&Value::Object(target_map))
        .map_err(|e| CoreError::Config(format!("failed to serialize plugin-auth.json: {e}")))?;
    Ok((out, merged))
}

/// Fallback static provider discovery from `package.json` `magpie.providers`
/// when the Bun sidecar cannot be launched during import.
pub fn static_plugin_providers(plugins: &[PluginConfig]) -> Vec<ProviderConfig> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for pl in plugins {
        if !pl.enabled || pl.kind == PluginKind::Middleware {
            continue;
        }
        let dir = Path::new(&pl.path);
        if !dir.is_dir() {
            continue;
        }
        let Ok(pkg_text) = std::fs::read_to_string(dir.join("package.json")) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&pkg_text) else {
            continue;
        };
        let Some(arr) = v.pointer("/magpie/providers").and_then(Value::as_array) else {
            continue;
        };
        for item in arr {
            let Some(pid) = item.as_str().map(str::trim).filter(|s| !s.is_empty() && !s.contains('/')) else {
                continue;
            };
            if seen.insert(pid.to_string()) {
                out.push(ProviderConfig {
                    id: pid.to_string(),
                    protocol: Protocol::OpenaiChat,
                    base_url: String::new(),
                    plugin: Some(pid.to_string()),
                    models: vec![],
                    account_strategy: Strategy::Order,
                    cooldown_secs: 60,
                    headers: BTreeMap::new(),
                    enabled: true,
                    accounts: vec![AccountConfig { id: "default".into(), api_key: String::new(), weight: 1, enabled: true }],
                });
            }
        }
    }
    out
}

fn is_middleware_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    [".middleware.js", ".middleware.mjs", ".gateway.js", ".gateway.mjs", ".agent.js", ".agent.mjs"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn short_plugin_id(raw: &str) -> String {
    let base = raw.rsplit('/').next().unwrap_or(raw);
    let mut s = base.to_string();
    for ext in [".mjs", ".cjs", ".js", ".middleware", ".gateway", ".agent"] {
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

fn npm_package_name(spec: &str) -> &str {
    if let Some(rest) = spec.strip_prefix('@') {
        if let Some((scope, pkg_and_ver)) = rest.split_once('/') {
            let pkg_end = pkg_and_ver.find('@').unwrap_or(pkg_and_ver.len());
            return &spec[..1 + scope.len() + 1 + pkg_end];
        }
        return spec;
    }
    spec.split('@').next().unwrap_or(spec)
}

fn normalize_git_repo(spec: &str) -> Option<String> {
    let trimmed = spec.trim();
    let no_frag = trimmed.split('#').next().unwrap_or(trimmed).trim_end_matches('/');
    let rest = if let Some(r) = no_frag.strip_prefix("github:") {
        r
    } else if let Some(r) = no_frag.strip_prefix("git+https://github.com/") {
        r
    } else if let Some(r) = no_frag.strip_prefix("https://github.com/") {
        r
    } else if let Some(r) = no_frag.strip_prefix("git+ssh://git@github.com/") {
        r
    } else {
        no_frag.strip_prefix("git@github.com:")?
    };
    let clean = rest.strip_suffix(".git").unwrap_or(rest).trim_matches('/');
    let (owner, repo) = clean.split_once('/')?;
    if owner.is_empty() || repo.is_empty() || repo.contains('/') {
        return None;
    }
    Some(format!("{}/{}", owner.to_ascii_lowercase(), repo.to_ascii_lowercase()))
}

fn resolve_installed_pkg_dir(plugins_dir: &Path, spec: &str) -> Option<PathBuf> {
    let target_repo = normalize_git_repo(spec);
    if let Ok(pkg_text) = std::fs::read_to_string(plugins_dir.join("package.json"))
        && let Ok(v) = serde_json::from_str::<Value>(&pkg_text)
        && let Some(deps) = v.get("dependencies").and_then(Value::as_object)
    {
        for (dep_name, dep_val) in deps {
            let Some(dep_spec) = dep_val.as_str() else {
                continue;
            };
            let matches_exact = dep_spec == spec;
            let matches_repo = target_repo.is_some() && normalize_git_repo(dep_spec) == target_repo;
            if matches_exact || matches_repo {
                let cand = plugins_dir.join("node_modules").join(dep_name);
                if cand.is_dir() {
                    return Some(cand);
                }
            }
        }
    }
    let direct = plugins_dir.join("node_modules").join(npm_package_name(spec));
    if direct.is_dir() {
        return Some(direct);
    }
    if let Some(repo_key) = target_repo
        && let Some((_, repo)) = repo_key.split_once('/')
    {
        let cand = plugins_dir.join("node_modules").join(repo);
        if cand.is_dir() {
            return Some(cand);
        }
    }
    None
}

fn has_non_empty_field(val: &Value, pointer: &str) -> bool {
    match val.pointer(pointer) {
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(m)) => !m.is_empty(),
        Some(Value::Bool(b)) => *b,
        Some(Value::Null) | None => false,
        Some(_) => true,
    }
}

fn classify_unsupported_magpie_pkg(dir: &Path) -> Option<&'static str> {
    let Ok(pkg_text) = std::fs::read_to_string(dir.join("package.json")) else {
        return None;
    };
    let Ok(v) = serde_json::from_str::<Value>(&pkg_text) else {
        return None;
    };
    if has_non_empty_field(&v, "/magpie/page") {
        return Some("HTML page plugin (out of scope in Sparrow)");
    }
    for ptr in ["/magpie/hooks", "/magpie/privacy", "/magpie/tools", "/magpie/tui"] {
        if has_non_empty_field(&v, ptr) {
            return Some("non-gateway Magpie plugin (out of scope in Sparrow)");
        }
    }
    None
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
    let ag = v.pointer("/sparrow/agent").and_then(Value::as_str).unwrap_or("");
    let mag = v.pointer("/magpie/agent").and_then(Value::as_str).unwrap_or("");
    !mw.trim().is_empty() || !gw.trim().is_empty() || !ag.trim().is_empty() || !mag.trim().is_empty()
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
    let file: MagpiePluginsFile =
        serde_json::from_str(strip_utf8_bom(json_str)).map_err(|e| CoreError::Config(format!("invalid Magpie plugins.json: {e}")))?;
    let mut report = ImportReport::default();
    let mut seen_ids = HashSet::new();
    let mut push_unique = |spec: &str, path: String, kind: PluginKind, off: bool, options: Map<String, Value>| {
        let base = short_plugin_id(spec);
        let id = if seen_ids.insert(base.clone()) {
            base
        } else {
            let mut chosen = base.clone();
            for i in 2.. {
                let cand = format!("{base}-{i}");
                if seen_ids.insert(cand.clone()) {
                    chosen = cand;
                    break;
                }
            }
            chosen
        };
        report.plugins.push(PluginConfig { id, path, kind, enabled: !off, options: strip_nulls_map(options) });
    };

    for entry in file.plugins {
        let spec = entry.spec.trim();
        if spec.is_empty() {
            report.warnings.push("skipped plugin with empty spec".into());
            continue;
        }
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
            let reason = classify_unsupported_magpie_pkg(&path_cand).unwrap_or("no supported gateway/middleware/agent/provider entry found in package");
            report.warnings.push(format!("skipped plugin {spec:?}: {reason}"));
            continue;
        }
        // Check installed directory inside magpie's plugins/ node_modules cache if provided.
        if let Some(dir) = magpie_plugins_dir
            && let Some(pkg_dir) = resolve_installed_pkg_dir(dir, spec)
        {
            if dir_has_middleware(&pkg_dir) {
                let kind = if dir_has_host_entry(&pkg_dir) { PluginKind::Auto } else { PluginKind::Middleware };
                push_unique(spec, pkg_dir.display().to_string(), kind, entry.off, entry.options);
                continue;
            }
            if dir_has_host_entry(&pkg_dir) {
                push_unique(spec, pkg_dir.display().to_string(), PluginKind::Provider, entry.off, entry.options);
                continue;
            }
            let reason = classify_unsupported_magpie_pkg(&pkg_dir).unwrap_or("no supported gateway/middleware/agent/provider entry found in package");
            report.warnings.push(format!("skipped plugin {spec:?}: {reason}"));
            continue;
        }
        report.warnings.push(format!("skipped plugin {spec:?}: install the package locally with bun or pass a local path"));
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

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

    #[test]
    fn tolerates_go_nulls_and_bom() {
        let providers_null = "\u{feff}{\"providers\": null, \"groups\": null}";
        let r = import_magpie_providers(providers_null).expect("null providers/groups");
        assert!(r.providers.is_empty());
        assert!(r.groups.is_empty());

        let detailed = "\u{feff}".to_string()
            + r#"{
                "providers": [
                    {
                        "id": "oa",
                        "key": "sk-oa-1",
                        "keyWeight": -3,
                        "keys": null,
                        "chat": "https://api.openai.com/v1",
                        "models": ["gpt-4.1", null, "", "gpt-4.1"],
                        "headers": null,
                        "routing": null
                    },
                    {
                        "id": "oa",
                        "key": "sk-dup",
                        "chat": "https://api.openai.com/v1"
                    },
                    {
                        "id": "gone",
                        "key": "sk-gone",
                        "chat": "https://api.example.com/v1",
                        "hidden": true
                    }
                ],
                "groups": [
                    {
                        "id": "dyn",
                        "members": null,
                        "match": ["oa/*"],
                        "off": null,
                        "weights": null,
                        "routing": null
                    },
                    {
                        "id": "weighted",
                        "members": ["oa/gpt-4.1:high", "oa/gpt-4.1-mini"],
                        "off": ["oa/gpt-4.1-mini"],
                        "weights": { "oa/gpt-4.1:high": 3, "oa/null-w": null },
                        "routing": "weight"
                    },
                    {
                        "id": "weighted",
                        "members": ["oa/gpt-4.1"]
                    }
                ]
            }"#;
        let r = import_magpie_providers(&detailed).expect("detailed nulls");
        assert_eq!(r.providers.len(), 1);
        assert_eq!(r.providers[0].accounts[0].weight, 1);
        assert_eq!(r.providers[0].models, vec!["gpt-4.1"]);
        assert_eq!(r.groups.len(), 1);
        assert_eq!(r.groups[0].id, "weighted");
        assert_eq!(r.groups[0].members.len(), 1);
        assert_eq!(r.groups[0].members[0].model, "gpt-4.1");
        assert_eq!(r.groups[0].members[0].weight, 3);
        assert!(r.warnings.iter().any(|w| w.contains("duplicate provider")));
        assert!(r.warnings.iter().any(|w| w.contains("hidden provider")));
        assert!(r.warnings.iter().any(|w| w.contains("match patterns")));
        assert!(r.warnings.iter().any(|w| w.contains("paused member")));
        assert!(r.warnings.iter().any(|w| w.contains("duplicate group")));

        let plugins_null = "\u{feff}{\"plugins\": null}";
        let pr = import_magpie_plugins(plugins_null, None).expect("null plugins");
        assert!(pr.plugins.is_empty());

        let plugins_opts_null = r#"{
            "plugins": [
                {
                    "spec": "/opt/plugins/my.agent.js",
                    "off": null,
                    "options": {
                        "keep": "yes",
                        "drop": null,
                        "nested": { "a": 1, "b": null },
                        "list": [1, null, "x"]
                    }
                }
            ]
        }"#;
        let pr = import_magpie_plugins(plugins_opts_null, None).expect("plugin options nulls");
        assert_eq!(pr.plugins.len(), 1);
        assert_eq!(pr.plugins[0].kind, PluginKind::Middleware);
        assert_eq!(pr.plugins[0].id, "my");
        assert!(pr.plugins[0].options.get("drop").is_none());
        assert_eq!(pr.plugins[0].options["nested"], serde_json::json!({ "a": 1 }));
        assert_eq!(pr.plugins[0].options["list"], serde_json::json!([1, "x"]));

        let cfg = Config { providers: r.providers, groups: r.groups, plugins: pr.plugins, ..Default::default() };
        cfg.validate().expect("valid config");
        let toml_text = cfg.to_toml().expect("toml serialize without nulls");
        let reparsed = Config::parse(&toml_text).expect("reparse");
        assert_eq!(reparsed, cfg);
    }

    #[test]
    fn resolves_scoped_git_and_page_plugins() {
        let base = std::env::temp_dir().join(format!("sparrow-import-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let pkg_dir = base.join("node_modules/@org/my-plugin");
        let gh_dir = base.join("node_modules/our-free-pkg");
        let page_dir = base.join("node_modules/@magpie-community/page-day-card");
        std::fs::create_dir_all(&pkg_dir).expect("mkdir");
        std::fs::create_dir_all(&gh_dir).expect("mkdir");
        std::fs::create_dir_all(&page_dir).expect("mkdir");
        std::fs::write(
            base.join("package.json"),
            r#"{"dependencies":{"our-free-pkg":"github:mu-zi-lee/magpie-our-free-model#main"}}"#,
        )
        .expect("root pkg");
        std::fs::write(pkg_dir.join("package.json"), r#"{"name":"@org/my-plugin","main":"index.js"}"#).expect("pkg");
        std::fs::write(pkg_dir.join("index.js"), "").expect("idx");
        std::fs::write(gh_dir.join("package.json"), r#"{"name":"our-free-pkg","main":"index.js"}"#).expect("gh pkg");
        std::fs::write(gh_dir.join("index.js"), "").expect("gh idx");
        std::fs::write(
            page_dir.join("package.json"),
            r#"{"name":"@magpie-community/page-day-card","magpie":{"page":"page.html"}}"#,
        )
        .expect("page pkg");

        let r = import_magpie_plugins(
            r#"{"plugins":[
                {"spec":"@org/my-plugin@1.2.3"},
                {"spec":"github:mu-zi-lee/magpie-our-free-model"},
                {"spec":"@magpie-community/page-day-card@latest"}
            ]}"#,
            Some(&base),
        )
        .expect("import");
        assert_eq!(r.plugins.len(), 2);
        assert_eq!(r.plugins[0].kind, PluginKind::Provider);
        assert_eq!(r.plugins[0].path, pkg_dir.display().to_string());
        assert_eq!(r.plugins[1].kind, PluginKind::Provider);
        assert_eq!(r.plugins[1].path, gh_dir.display().to_string());
        assert_eq!(r.warnings.len(), 1);
        assert!(r.warnings[0].contains("HTML page plugin"), "unexpected warning: {}", r.warnings[0]);
        assert!(!r.warnings[0].contains("install the package locally"));
        assert_eq!(npm_package_name("plain-pkg@2.0.0"), "plain-pkg");
        assert_eq!(npm_package_name("@org/my-plugin@1.2.3"), "@org/my-plugin");
        assert_eq!(npm_package_name("@org/my-plugin"), "@org/my-plugin");
        assert_eq!(normalize_git_repo("github:Owner/Repo#v1"), Some("owner/repo".into()));
        assert_eq!(normalize_git_repo("git+https://github.com/Owner/Repo.git"), Some("owner/repo".into()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn merges_plugin_providers_and_flattens_nested_groups() {
        let plugin_providers = vec![
            ProviderConfig {
                id: "workbuddy-ai".into(),
                protocol: Protocol::OpenaiChat,
                base_url: "https://www.workbuddy.ai/v2".into(),
                plugin: Some("workbuddy-ai".into()),
                models: vec!["deepseek-v4.1-flash".into(), "glm-5.3-flash".into()],
                account_strategy: Strategy::Order,
                cooldown_secs: 60,
                headers: BTreeMap::new(),
                enabled: true,
                accounts: vec![AccountConfig { id: "default".into(), api_key: String::new(), weight: 1, enabled: true }],
            },
            ProviderConfig {
                id: "orcarouter".into(),
                protocol: Protocol::OpenaiChat,
                base_url: String::new(),
                plugin: Some("orcarouter".into()),
                models: vec!["z-ai/glm-5.3-flash-free".into()],
                account_strategy: Strategy::Order,
                cooldown_secs: 60,
                headers: BTreeMap::new(),
                enabled: true,
                accounts: vec![AccountConfig { id: "default".into(), api_key: String::new(), weight: 1, enabled: true }],
            },
        ];
        let json = r#"{
            "providers": [
                {
                    "id": "workbuddy-ai",
                    "models": ["deepseek-v4.1-flash"],
                    "routing": "rotate",
                    "headers": { "x-custom": "1" },
                    "off": false
                }
            ],
            "groups": [
                {
                    "id": "inner",
                    "members": ["workbuddy-ai/deepseek-v4.1-flash:high", "group/outer"],
                    "weights": { "workbuddy-ai/deepseek-v4.1-flash:high": 2 }
                },
                {
                    "id": "outer",
                    "members": ["group/inner", "orcarouter/z-ai/glm-5.3-flash-free"],
                    "weights": { "group/inner": 3 }
                }
            ]
        }"#;
        let r = import_magpie_providers_with_plugins(json, &plugin_providers, &HashSet::new()).expect("import");
        assert_eq!(r.providers.len(), 2);
        let wb = r.providers.iter().find(|p| p.id == "workbuddy-ai").expect("wb");
        assert_eq!(wb.plugin.as_deref(), Some("workbuddy-ai"));
        assert_eq!(wb.models, vec!["deepseek-v4.1-flash"]);
        assert_eq!(wb.account_strategy, Strategy::Rotate);
        assert_eq!(wb.headers.get("x-custom").map(String::as_str), Some("1"));
        assert!(r.providers.iter().any(|p| p.id == "orcarouter" && p.plugin.as_deref() == Some("orcarouter")));

        let outer = r.groups.iter().find(|g| g.id == "outer").expect("outer");
        assert_eq!(outer.members.len(), 2);
        assert_eq!(outer.members[0].provider, "workbuddy-ai");
        assert_eq!(outer.members[0].model, "deepseek-v4.1-flash");
        assert_eq!(outer.members[0].weight, 6);
        assert_eq!(outer.members[1].provider, "orcarouter");
        assert!(r.warnings.iter().any(|w| w.contains("cycle")));
    }

    #[test]
    fn merges_plugin_auth_preserving_existing() {
        let magpie = "\u{feff}{\"wb\":{\"type\":\"api\",\"key\":\"new\"},\"other\":{\"type\":\"api\",\"key\":\"k2\"}}";
        let existing = r#"{"wb":{"type":"api","key":"keep"}}"#;
        let (merged, count) = merge_plugin_auth(magpie, Some(existing), false).expect("merge keep");
        assert_eq!(count, 1);
        let v: Value = serde_json::from_str(&merged).expect("json");
        assert_eq!(v["wb"]["key"], "keep");
        assert_eq!(v["other"]["key"], "k2");

        let (merged_ow, count_ow) = merge_plugin_auth(magpie, Some(existing), true).expect("merge overwrite");
        assert_eq!(count_ow, 2);
        let v_ow: Value = serde_json::from_str(&merged_ow).expect("json");
        assert_eq!(v_ow["wb"]["key"], "new");
    }
}
