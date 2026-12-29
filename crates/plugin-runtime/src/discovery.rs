//! Magpie middleware entry discovery (`*.middleware.js`, `*.gateway.js`, or
//! `package.json` `magpie.middleware` / `magpie.gateway`).

use std::path::{Path, PathBuf};

use serde_json::Value;
use sparrow_core::PluginConfig;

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
    for ext in [".mjs", ".cjs", ".js", ".middleware", ".gateway"] {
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
        let lower = raw_path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
        let valid = [".middleware.js", ".middleware.mjs", ".gateway.js", ".gateway.mjs"].iter().any(|ext| lower.ends_with(ext));
        if !valid {
            return Err(format!("middleware file {} must end in .middleware.js/.mjs or .gateway.js/.mjs", raw_path.display()));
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
        .ok_or_else(|| "package.json has neither magpie.middleware nor magpie.gateway".to_string())?;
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
