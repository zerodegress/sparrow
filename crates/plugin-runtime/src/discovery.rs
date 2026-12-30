//! Magpie middleware entry discovery (`*.middleware.js`, `*.gateway.js`, or
//! `package.json` `magpie.middleware` / `magpie.gateway`).

use std::path::{Path, PathBuf};

use serde_json::Value;
use sparrow_core::{PluginConfig, PluginKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginCapabilitiesKind {
    MiddlewareOnly,
    ProviderOnly,
    Both,
}

impl PluginCapabilitiesKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MiddlewareOnly => "middleware",
            Self::ProviderOnly => "provider",
            Self::Both => "both",
        }
    }

    pub fn has_middleware(self) -> bool {
        matches!(self, Self::MiddlewareOnly | Self::Both)
    }

    pub fn has_provider(self) -> bool {
        matches!(self, Self::ProviderOnly | Self::Both)
    }
}

fn is_middleware_filename(path: &Path) -> bool {
    let lower = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    [".middleware.js", ".middleware.mjs", ".gateway.js", ".gateway.mjs", ".agent.js", ".agent.mjs"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn dir_has_host_entry(dir: &Path) -> bool {
    if let Ok(pkg_text) = std::fs::read_to_string(dir.join("package.json"))
        && let Ok(pkg) = serde_json::from_str::<Value>(&pkg_text)
    {
        if pkg.get("main").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()) {
            return true;
        }
        if pkg.get("exports").is_some_and(|e| !e.is_null()) {
            return true;
        }
    }
    ["index.ts", "index.tsx", "index.js", "index.mjs", "index.cjs"].iter().any(|f| dir.join(f).is_file())
}

fn dir_has_middleware_entry(dir: &Path) -> bool {
    let Ok(pkg_text) = std::fs::read_to_string(dir.join("package.json")) else {
        return false;
    };
    let Ok(pkg) = serde_json::from_str::<Value>(&pkg_text) else {
        return false;
    };
    let mw = pkg.pointer("/magpie/middleware").and_then(Value::as_str).unwrap_or("");
    let gw = pkg.pointer("/magpie/gateway").and_then(Value::as_str).unwrap_or("");
    let ag = pkg.pointer("/sparrow/agent").and_then(Value::as_str).unwrap_or("");
    let mag = pkg.pointer("/magpie/agent").and_then(Value::as_str).unwrap_or("");
    !mw.trim().is_empty() || !gw.trim().is_empty() || !ag.trim().is_empty() || !mag.trim().is_empty()
}

/// Classify whether a plugin runs in the QuickJS middleware runtime, the lazy
/// Bun OpenCode provider sidecar, or both.
pub fn classify(cfg: &PluginConfig) -> PluginCapabilitiesKind {
    match cfg.kind {
        PluginKind::Middleware => return PluginCapabilitiesKind::MiddlewareOnly,
        PluginKind::Provider => return PluginCapabilitiesKind::ProviderOnly,
        PluginKind::Auto => {}
    }
    let raw_path = PathBuf::from(&cfg.path);
    if raw_path.is_file() {
        return if is_middleware_filename(&raw_path) {
            PluginCapabilitiesKind::MiddlewareOnly
        } else {
            PluginCapabilitiesKind::ProviderOnly
        };
    }
    if raw_path.is_dir() {
        let has_mw = dir_has_middleware_entry(&raw_path);
        let has_host = dir_has_host_entry(&raw_path);
        return match (has_mw, has_host) {
            (true, true) => PluginCapabilitiesKind::Both,
            (true, false) => PluginCapabilitiesKind::MiddlewareOnly,
            (false, true) => PluginCapabilitiesKind::ProviderOnly,
            (false, false) => PluginCapabilitiesKind::MiddlewareOnly,
        };
    }
    if is_middleware_filename(&raw_path) {
        PluginCapabilitiesKind::MiddlewareOnly
    } else {
        PluginCapabilitiesKind::ProviderOnly
    }
}

#[derive(Debug, Clone)]
pub struct DiscoveredPlugin {
    pub id: String,
    pub short_name: String,
    pub root_dir: PathBuf,
    pub entry_file: PathBuf,
    pub options_json: String,
}

fn sanitize_short(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() { "plugin".into() } else { trimmed.to_string() }
}

fn file_short_name(file: &Path) -> String {
    let mut name = file.file_name().and_then(|n| n.to_str()).unwrap_or("plugin").to_string();
    for ext in [".mjs", ".cjs", ".js", ".middleware", ".gateway", ".agent"] {
        if let Some(stripped) = name.strip_suffix(ext) {
            name = stripped.to_string();
        }
    }
    sanitize_short(&name)
}

fn pkg_short_name(pkg_name: &str) -> String {
    let after_scope = pkg_name.rsplit('/').next().unwrap_or(pkg_name);
    let stripped = after_scope.strip_prefix("middleware-").unwrap_or(after_scope);
    sanitize_short(stripped)
}

pub fn discover(cfg: &PluginConfig) -> Result<DiscoveredPlugin, String> {
    let raw_path = PathBuf::from(&cfg.path);
    let meta = std::fs::metadata(&raw_path).map_err(|e| format!("cannot access {}: {e}", raw_path.display()))?;
    let options_json = serde_json::to_string(&Value::Object(cfg.options.clone())).unwrap_or_else(|_| "{}".into());

    if meta.is_file() {
        if !is_middleware_filename(&raw_path) {
            return Err(format!("plugin file {} must end in .middleware.js/.mjs, .gateway.js/.mjs, or .agent.js/.mjs", raw_path.display()));
        }
        let canon = raw_path.canonicalize().map_err(|e| format!("canonicalize {}: {e}", raw_path.display()))?;
        let root_dir = canon.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
        let short_name = if !cfg.id.is_empty() { sanitize_short(&cfg.id) } else { file_short_name(&canon) };
        return Ok(DiscoveredPlugin { id: cfg.id.clone(), short_name, root_dir, entry_file: canon, options_json });
    }

    let root_dir = raw_path.canonicalize().map_err(|e| format!("canonicalize {}: {e}", raw_path.display()))?;
    let pkg_path = root_dir.join("package.json");
    let pkg_text = std::fs::read_to_string(&pkg_path).map_err(|e| format!("missing package.json in {}: {e}", root_dir.display()))?;
    let pkg: Value = serde_json::from_str(&pkg_text).map_err(|e| format!("invalid package.json: {e}"))?;
    let entry_rel = pkg
        .pointer("/magpie/middleware")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| pkg.pointer("/magpie/gateway").and_then(Value::as_str).filter(|s| !s.trim().is_empty()))
        .or_else(|| pkg.pointer("/sparrow/agent").and_then(Value::as_str).filter(|s| !s.trim().is_empty()))
        .or_else(|| pkg.pointer("/magpie/agent").and_then(Value::as_str).filter(|s| !s.trim().is_empty()))
        .ok_or_else(|| "package.json has none of magpie.middleware, magpie.gateway, sparrow.agent, or magpie.agent".to_string())?;
    let joined = root_dir.join(entry_rel.trim());
    let entry_file = joined.canonicalize().map_err(|e| format!("middleware entry {entry_rel:?} not found: {e}"))?;
    if !entry_file.starts_with(&root_dir) {
        return Err(format!("middleware entry {entry_rel:?} escapes plugin root directory"));
    }
    let short_name = pkg
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(pkg_short_name)
        .unwrap_or_else(|| sanitize_short(&cfg.id));
    Ok(DiscoveredPlugin { id: cfg.id.clone(), short_name, root_dir, entry_file, options_json })
}

pub fn is_valid_strategy_name(name: &str) -> bool {
    let valid_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) && name.chars().all(valid_char)
}
