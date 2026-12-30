//! DeepSeek Harness (`dsh`) and DS Bot (`ds-bot`) format-preserving configuration
//! adapters.
//!
//! Both DSH (>= 0.1.5) and DS Bot store custom providers inside a profile's
//! `cordis.patch.yml` (`llm-pi-ai` entry -> `providers.sparrow`), default model
//! in `agent-default-model`, and the gateway API key in BOTH `<home>/.env` and
//! owner-only (`0600`) `<home>/.credentials.yaml` (`refs.SPARROW_GATEWAY_KEY`),
//! because the Electron desktop apps read only `.credentials.yaml`.
//!
//! Top-level YAML entries (`- id: ...`) are split verbatim so comments, `!!js`
//! tags, and unrelated blocks survive byte-for-byte.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::agents::{normalize_gateway_root, urls_equivalent};
use crate::state::{WiredRecord, hash_secret, now_unix};
use crate::{AgentKind, AgentStatus, ConnectOptions, WireState, WiringError};

const MARK: &str = "# sparrow";
const PROVIDER_ROUTE: &str = "sparrow";
const KEY_ENV_NAME: &str = "SPARROW_GATEWAY_KEY";
const DEFAULT_API_KEY: &str = "sparrow";
const STREAM_IDLE_TIMEOUT_MS: u64 = 600_000;

fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

fn xdg_config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"))
}

fn has_bin(name: &str) -> bool {
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if dir.join(name).is_file() {
                return true;
            }
        }
    }
    false
}

fn dsh_desktop_app_present() -> bool {
    ["/usr/lib/deepseek-harness-desktop", "/opt/DeepSeek Harness", "/Applications/DeepSeek Harness.app"]
        .iter()
        .any(|p| Path::new(p).exists())
}

pub fn dsh_home_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("DSH_HOME")
        && !d.is_empty()
    {
        return PathBuf::from(d);
    }
    home_dir().join(".dsh")
}

pub fn dsbot_home_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("DS_BOT_HOME")
        && !d.is_empty()
    {
        return PathBuf::from(d);
    }
    let user_data = std::env::var_os("DS_BOT_SHELL_DATA")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| xdg_config_dir().join("DS Bot"));
    let loc_candidates = [
        user_data.join("locations.json"),
        xdg_config_dir().join("DeepSeek Bot").join("locations.json"),
    ];
    for loc in loc_candidates {
        if let Ok(text) = std::fs::read_to_string(&loc)
            && let Ok(v) = serde_json::from_str::<Value>(&text)
            && let Some(dir) = v.get("dataDir").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
        {
            return PathBuf::from(dir);
        }
    }
    home_dir().join(".ds-bot")
}

pub fn default_config_path(kind: AgentKind) -> PathBuf {
    match kind {
        AgentKind::Dsh => {
            let home = dsh_home_dir();
            let desktop = home.join("profiles").join("desktop").join("cordis.patch.yml");
            let web = home.join("profiles").join("web").join("cordis.patch.yml");
            if desktop.exists() {
                return desktop;
            }
            if web.exists() {
                return web;
            }
            if let Ok(entries) = std::fs::read_dir(home.join("profiles")) {
                for entry in entries.flatten() {
                    let cand = entry.path().join("cordis.patch.yml");
                    if cand.exists() {
                        return cand;
                    }
                }
            }
            if dsh_desktop_app_present() { desktop } else { web }
        }
        AgentKind::DsBot => dsbot_home_dir().join("profiles").join("ds-bot").join("cordis.patch.yml"),
        _ => PathBuf::from("cordis.patch.yml"),
    }
}

pub fn is_installed(kind: AgentKind, path: &Path) -> bool {
    if path.exists() {
        return true;
    }
    match kind {
        AgentKind::Dsh => dsh_home_dir().exists() || has_bin("dsh") || has_bin("deepseek-harness") || dsh_desktop_app_present(),
        AgentKind::DsBot => {
            dsbot_home_dir().exists()
                || has_bin("dsbot")
                || xdg_config_dir().join("DS Bot").exists()
                || xdg_config_dir().join("DeepSeek Bot").exists()
        }
        _ => false,
    }
}

fn infer_home_from_patch_path(patch_path: &Path) -> PathBuf {
    // `<home>/profiles/<profile>/cordis.patch.yml` -> `<home>`
    if let Some(profile_dir) = patch_path.parent()
        && let Some(profiles_dir) = profile_dir.parent()
        && profiles_dir.file_name().and_then(|n| n.to_str()) == Some("profiles")
        && let Some(home) = profiles_dir.parent()
    {
        return home.to_path_buf();
    }
    patch_path.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."))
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

fn write_private(path: &Path, content: &str) -> Result<(), WiringError> {
    write_config(path, content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            let mut perms = meta.permissions();
            perms.set_mode(0o600);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Top-level YAML block splitter (preserves comments & `!!js` tags verbatim)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct YamlBlock {
    id: Option<String>,
    text: String,
}

fn parse_item_id(line: &str) -> Option<String> {
    let rest = line.strip_prefix("- id:")?;
    let before_comment = rest.split('#').next().unwrap_or(rest).trim();
    let unquoted = before_comment.trim_matches(|c| c == '"' || c == '\'').trim();
    if unquoted.is_empty() { None } else { Some(unquoted.to_string()) }
}

fn split_patch_blocks(src: &str) -> (String, Vec<YamlBlock>) {
    let mut header = Vec::new();
    let mut blocks: Vec<YamlBlock> = Vec::new();
    let mut cur_id: Option<String> = None;
    let mut cur_lines: Vec<String> = Vec::new();
    let mut started = false;

    for line in src.lines() {
        let is_new_item = line.starts_with("- ");
        if is_new_item {
            if started {
                blocks.push(YamlBlock { id: cur_id.take(), text: cur_lines.join("\n") });
                cur_lines.clear();
            }
            started = true;
            cur_id = parse_item_id(line);
            cur_lines.push(line.to_string());
        } else if !started {
            header.push(line.to_string());
        } else {
            cur_lines.push(line.to_string());
        }
    }
    if started {
        blocks.push(YamlBlock { id: cur_id, text: cur_lines.join("\n") });
    }
    (header.join("\n"), blocks)
}

fn join_patch_blocks(header: &str, blocks: &[YamlBlock]) -> String {
    let mut out = String::new();
    let hdr = header.trim_end_matches('\n');
    if !hdr.is_empty() {
        out.push_str(hdr);
        out.push('\n');
        if !blocks.is_empty() && !hdr.ends_with("\n\n") {
            out.push('\n');
        }
    }
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(b.text.trim_end_matches('\n'));
        out.push('\n');
    }
    out
}

fn yaml_quote(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn render_sparrow_route(base_url: &str, models: &[String], indent: &str) -> String {
    let mut out = Vec::new();
    out.push(format!("{indent}{PROVIDER_ROUTE}: {MARK}"));
    out.push(format!("{indent}  displayName: Sparrow"));
    out.push(format!("{indent}  apiKeyEnv: {KEY_ENV_NAME}"));
    out.push(format!("{indent}  api: openai-completions"));
    out.push(format!("{indent}  baseURL: {}", yaml_quote(base_url)));
    out.push(format!("{indent}  streamIdleTimeoutMs: {STREAM_IDLE_TIMEOUT_MS}"));
    if models.is_empty() {
        out.push(format!("{indent}  models: []"));
    } else {
        out.push(format!("{indent}  models:"));
        for m in models {
            out.push(format!("{indent}    - id: {}", yaml_quote(m)));
            out.push(format!("{indent}      name: {}", yaml_quote(m)));
        }
    }
    out.join("\n")
}

fn render_llm_pi_ai_block(base_url: &str, models: &[String]) -> String {
    format!(
        "- id: llm-pi-ai {MARK}\n  config:\n    providers:\n{}",
        render_sparrow_route(base_url, models, "      ")
    )
}

fn upsert_sparrow_in_llm_block(block: &str, base_url: &str, models: &[String]) -> String {
    let lines: Vec<&str> = block.lines().collect();
    // Locate `providers:` inside this block.
    let prov_idx = lines.iter().position(|l| l.trim_start().starts_with("providers:"));
    let Some(prov_idx) = prov_idx else {
        // Append providers section cleanly at end of config block.
        let mut next = block.trim_end().to_string();
        if !lines.iter().any(|l| l.trim_start().starts_with("config:")) {
            next.push_str("\n  config:");
        }
        next.push_str("\n    providers:\n");
        next.push_str(&render_sparrow_route(base_url, models, "      "));
        return next;
    };
    let prov_indent = lines[prov_idx].len() - lines[prov_idx].trim_start().len();
    let child_indent = " ".repeat(prov_indent + 2);
    let route_prefix = format!("{child_indent}{PROVIDER_ROUTE}:");

    // Find end of `providers:` mapping.
    let mut prov_end = lines.len();
    for (i, line) in lines.iter().enumerate().skip(prov_idx + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = line.len() - line.trim_start().len();
        if ind <= prov_indent {
            prov_end = i;
            break;
        }
    }

    // Check if `sparrow:` already exists under `providers:`.
    let existing_start = (prov_idx + 1..prov_end).find(|&i| lines[i].starts_with(&route_prefix));
    let route_block = render_sparrow_route(base_url, models, &child_indent);

    let mut out_lines: Vec<String> = Vec::new();
    if let Some(start) = existing_start {
        let mut end = prov_end;
        for (i, line) in lines.iter().enumerate().take(prov_end).skip(start + 1) {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let ind = line.len() - line.trim_start().len();
            if ind <= prov_indent + 2 {
                end = i;
                break;
            }
        }
        out_lines.extend(lines[..start].iter().map(|s| (*s).to_string()));
        out_lines.push(route_block);
        out_lines.extend(lines[end..].iter().map(|s| (*s).to_string()));
    } else {
        out_lines.extend(lines[..prov_end].iter().map(|s| (*s).to_string()));
        out_lines.push(route_block);
        out_lines.extend(lines[prov_end..].iter().map(|s| (*s).to_string()));
    }
    out_lines.join("\n")
}

fn remove_sparrow_from_llm_block(block: &str) -> Option<String> {
    if block.lines().next().is_some_and(|l| l.contains(MARK)) {
        return None;
    }
    let lines: Vec<&str> = block.lines().collect();
    let Some(prov_idx) = lines.iter().position(|l| l.trim_start().starts_with("providers:")) else {
        return Some(block.to_string());
    };
    let prov_indent = lines[prov_idx].len() - lines[prov_idx].trim_start().len();
    let route_prefix = format!("{}{PROVIDER_ROUTE}:", " ".repeat(prov_indent + 2));
    let mut prov_end = lines.len();
    for (i, line) in lines.iter().enumerate().skip(prov_idx + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = line.len() - line.trim_start().len();
        if ind <= prov_indent {
            prov_end = i;
            break;
        }
    }
    let Some(start) = (prov_idx + 1..prov_end).find(|&i| lines[i].starts_with(&route_prefix)) else {
        return Some(block.to_string());
    };
    let mut end = prov_end;
    for (i, line) in lines.iter().enumerate().take(prov_end).skip(start + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = line.len() - line.trim_start().len();
        if ind <= prov_indent + 2 {
            end = i;
            break;
        }
    }
    let mut out_lines: Vec<&str> = Vec::new();
    out_lines.extend_from_slice(&lines[..start]);
    out_lines.extend_from_slice(&lines[end..]);
    Some(out_lines.join("\n"))
}

fn render_default_model_block(model: &str) -> String {
    format!(
        "- id: agent-default-model {MARK}\n  config:\n    provider: {PROVIDER_ROUTE}\n    model: {}",
        yaml_quote(model)
    )
}

fn extract_sparrow_route_url(block: &str) -> Option<String> {
    let mut in_sparrow = false;
    let mut sparrow_indent = 0usize;
    for line in block.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = line.len() - line.trim_start().len();
        if trimmed.starts_with(&format!("{PROVIDER_ROUTE}:")) {
            in_sparrow = true;
            sparrow_indent = ind;
            continue;
        }
        if in_sparrow {
            if ind <= sparrow_indent {
                in_sparrow = false;
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("baseURL:") {
                let val = rest.trim().trim_matches(|c| c == '"' || c == '\'');
                return Some(val.to_string());
            }
        }
    }
    None
}

fn extract_default_model(block: &str) -> Option<(String, String)> {
    let mut provider = None;
    let mut model = None;
    for line in block.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("provider:") {
            provider = Some(rest.trim().trim_matches(|c| c == '"' || c == '\'').to_string());
        } else if let Some(rest) = trimmed.strip_prefix("model:") {
            model = Some(rest.trim().trim_matches(|c| c == '"' || c == '\'').to_string());
        }
    }
    Some((provider?, model?))
}

// ---------------------------------------------------------------------------
// `.env` and `.credentials.yaml` helpers
// ---------------------------------------------------------------------------

pub(crate) fn get_env_value(src: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix(&prefix) {
            return Some(rest.trim().trim_matches(|c| c == '"' || c == '\'').to_string());
        }
    }
    None
}

pub(crate) fn set_env_value(src: &str, key: &str, value: &str) -> String {
    let prefix = format!("{key}=");
    let formatted = format!("{key}={value}");
    let mut found = false;
    let mut lines: Vec<String> = src
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            if !trimmed.starts_with('#') && trimmed.starts_with(&prefix) {
                found = true;
                formatted.clone()
            } else {
                line.to_string()
            }
        })
        .collect();
    if !found {
        lines.push(formatted);
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

pub(crate) fn del_env_value(src: &str, key: &str) -> String {
    let prefix = format!("{key}=");
    let lines: Vec<&str> = src
        .lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            trimmed.starts_with('#') || !trimmed.starts_with(&prefix)
        })
        .collect();
    if lines.is_empty() {
        String::new()
    } else {
        let mut out = lines.join("\n");
        out.push('\n');
        out
    }
}

fn get_cred_ref(src: &str, key: &str) -> Option<String> {
    let mut in_refs = false;
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with("refs:") {
            in_refs = true;
            continue;
        }
        if in_refs {
            if !line.starts_with(' ') && !line.starts_with('\t') {
                in_refs = false;
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix(&format!("{key}:")) {
                return Some(rest.trim().trim_matches(|c| c == '"' || c == '\'').to_string());
            }
        }
    }
    None
}

fn set_cred_ref(src: &str, key: &str, value: &str) -> String {
    let entry = format!("  {key}: {}", yaml_quote(value));
    if src.trim().is_empty() {
        return format!("version: 1\nrefs:\n{entry}\n");
    }
    let lines: Vec<&str> = src.lines().collect();
    let Some(refs_idx) = lines.iter().position(|l| l.trim() == "refs:") else {
        let mut out = src.trim_end().to_string();
        out.push_str(&format!("\nrefs:\n{entry}\n"));
        return out;
    };
    let mut refs_end = lines.len();
    for (i, line) in lines.iter().enumerate().skip(refs_idx + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !line.starts_with(' ') && !line.starts_with('\t') {
            refs_end = i;
            break;
        }
    }
    let target = (refs_idx + 1..refs_end).find(|&i| lines[i].trim_start().starts_with(&format!("{key}:")));
    let mut out: Vec<String> = Vec::new();
    if let Some(idx) = target {
        out.extend(lines[..idx].iter().map(|s| (*s).to_string()));
        out.push(entry);
        out.extend(lines[idx + 1..].iter().map(|s| (*s).to_string()));
    } else {
        out.extend(lines[..refs_end].iter().map(|s| (*s).to_string()));
        out.push(entry);
        out.extend(lines[refs_end..].iter().map(|s| (*s).to_string()));
    }
    let mut res = out.join("\n");
    res.push('\n');
    res
}

fn del_cred_ref(src: &str, key: &str) -> String {
    let lines: Vec<&str> = src.lines().collect();
    let Some(refs_idx) = lines.iter().position(|l| l.trim() == "refs:") else {
        return src.to_string();
    };
    let mut out = Vec::new();
    let mut in_refs = false;
    for (i, line) in lines.iter().enumerate() {
        if i == refs_idx {
            in_refs = true;
            out.push(*line);
            continue;
        }
        if in_refs {
            let trimmed = line.trim();
            if !trimmed.is_empty() && !trimmed.starts_with('#') && !line.starts_with(' ') && !line.starts_with('\t') {
                in_refs = false;
            } else if trimmed.starts_with(&format!("{key}:")) {
                continue;
            }
        }
        out.push(*line);
    }
    let mut res = out.join("\n");
    if !res.is_empty() {
        res.push('\n');
    }
    res
}

// ---------------------------------------------------------------------------
// Public connect / disconnect / status entry points
// ---------------------------------------------------------------------------

pub fn connect(kind: AgentKind, path: &Path, opts: &ConnectOptions, existing: Option<&WiredRecord>) -> Result<WiredRecord, WiringError> {
    let (src, existed) = read_or_empty(path)?;
    let root = normalize_gateway_root(&opts.gateway_url);
    let base_url = format!("{root}/v1");
    let token = opts.api_key.as_deref().filter(|s| !s.is_empty()).unwrap_or(DEFAULT_API_KEY);
    let home = infer_home_from_patch_path(path);

    let (header, mut blocks) = split_patch_blocks(&src);

    let mut models = opts.available_models.clone();
    if let Some(m) = &opts.model
        && !models.contains(m)
    {
        models.insert(0, m.clone());
    }

    let previous_raw_content = existing
        .and_then(|r| r.previous_raw_content.clone())
        .or_else(|| if existed { Some(src.clone()) } else { None });

    // Upsert `llm-pi-ai` block containing `providers.sparrow`.
    if let Some(pos) = blocks.iter().position(|b| b.id.as_deref() == Some("llm-pi-ai")) {
        blocks[pos].text = upsert_sparrow_in_llm_block(&blocks[pos].text, &base_url, &models);
    } else {
        blocks.push(YamlBlock {
            id: Some("llm-pi-ai".into()),
            text: render_llm_pi_ai_block(&base_url, &models),
        });
    }

    // Upsert `agent-default-model` only when a model is selected.
    let mut expected = BTreeMap::new();
    expected.insert("llm-pi-ai.providers.sparrow.baseURL".into(), json!(base_url));
    if let Some(m) = &opts.model {
        if let Some(pos) = blocks.iter().position(|b| b.id.as_deref() == Some("agent-default-model")) {
            blocks[pos].text = render_default_model_block(m);
        } else {
            blocks.push(YamlBlock {
                id: Some("agent-default-model".into()),
                text: render_default_model_block(m),
            });
        }
        expected.insert("agent-default-model.model".into(), json!(m));
    }

    let next_patch = join_patch_blocks(&header, &blocks);
    write_config(path, &next_patch)?;

    // Companion files: `.env` and owner-only `.credentials.yaml`.
    let mut extra_files = existing.map(|r| r.extra_files.clone()).unwrap_or_default();
    let env_path = home.join(".env");
    let (env_src, env_existed) = read_or_empty(&env_path)?;
    extra_files.entry(".env".into()).or_insert_with(|| if env_existed { get_env_value(&env_src, KEY_ENV_NAME) } else { None });
    write_config(&env_path, &set_env_value(&env_src, KEY_ENV_NAME, token))?;

    let creds_path = home.join(".credentials.yaml");
    let (creds_src, creds_existed) = read_or_empty(&creds_path)?;
    extra_files
        .entry(".credentials.yaml".into())
        .or_insert_with(|| if creds_existed { get_cred_ref(&creds_src, KEY_ENV_NAME) } else { None });
    write_private(&creds_path, &set_cred_ref(&creds_src, KEY_ENV_NAME, token))?;

    let mut expected_hashes = BTreeMap::new();
    let key_hash = hash_secret(token);
    expected_hashes.insert("env.SPARROW_GATEWAY_KEY".into(), key_hash.clone());
    expected_hashes.insert("credentials.SPARROW_GATEWAY_KEY".into(), key_hash);

    Ok(WiredRecord {
        agent: kind.as_str().to_string(),
        config_path: path.to_path_buf(),
        gateway_url: root,
        model: opts.model.clone(),
        expected,
        expected_hashes,
        previous: BTreeMap::new(),
        previous_toml_table: None,
        previous_raw_content,
        expected_text: None,
        extra_files,
        created_parents: Vec::new(),
        file_existed: existing.map(|r| r.file_existed).unwrap_or(existed),
        wired_at_unix: now_unix(),
    })
}

pub fn disconnect(rec: &WiredRecord) -> Result<(), WiringError> {
    let home = infer_home_from_patch_path(&rec.config_path);
    let (src, existed) = read_or_empty(&rec.config_path)?;
    if existed {
        let (header, blocks) = split_patch_blocks(&src);
        let prev_blocks = rec.previous_raw_content.as_deref().map(split_patch_blocks).map(|(_, b)| b).unwrap_or_default();
        let mut next_blocks = Vec::new();
        for b in blocks {
            match b.id.as_deref() {
                Some("llm-pi-ai") => {
                    if let Some(updated) = remove_sparrow_from_llm_block(&b.text) {
                        next_blocks.push(YamlBlock { id: b.id, text: updated });
                    }
                }
                Some("agent-default-model") if b.text.lines().next().is_some_and(|l| l.contains(MARK)) => {
                    if let Some(orig) = prev_blocks.iter().find(|pb| pb.id.as_deref() == Some("agent-default-model")) {
                        next_blocks.push(orig.clone());
                    }
                }
                _ => next_blocks.push(b),
            }
        }
        write_config(&rec.config_path, &join_patch_blocks(&header, &next_blocks))?;
    }

    // Restore `.env`
    let env_path = home.join(".env");
    if env_path.exists() {
        let (env_src, _) = read_or_empty(&env_path)?;
        let next = match rec.extra_files.get(".env").and_then(|o| o.as_deref()) {
            Some(old) => set_env_value(&env_src, KEY_ENV_NAME, old),
            None => del_env_value(&env_src, KEY_ENV_NAME),
        };
        write_config(&env_path, &next)?;
    }

    // Restore `.credentials.yaml`
    let creds_path = home.join(".credentials.yaml");
    if creds_path.exists() {
        let (creds_src, _) = read_or_empty(&creds_path)?;
        let next = match rec.extra_files.get(".credentials.yaml").and_then(|o| o.as_deref()) {
            Some(old) => set_cred_ref(&creds_src, KEY_ENV_NAME, old),
            None => del_cred_ref(&creds_src, KEY_ENV_NAME),
        };
        write_private(&creds_path, &next)?;
    }
    Ok(())
}

pub fn status(kind: AgentKind, path: &Path, rec: Option<&WiredRecord>) -> AgentStatus {
    let installed = is_installed(kind, path);
    let Some(rec) = rec else {
        return AgentStatus::disconnected_builtin(kind, path.to_path_buf(), installed);
    };
    let mut drift = Vec::new();
    match std::fs::read_to_string(&rec.config_path) {
        Ok(src) => {
            let (_, blocks) = split_patch_blocks(&src);
            if let Some(exp_url) = rec.expected.get("llm-pi-ai.providers.sparrow.baseURL").and_then(Value::as_str) {
                match blocks.iter().find(|b| b.id.as_deref() == Some("llm-pi-ai")).and_then(|b| extract_sparrow_route_url(&b.text)) {
                    Some(actual) if urls_equivalent(&actual, exp_url) => {}
                    Some(actual) => drift.push(format!("baseURL changed (expected {exp_url}, got {actual})")),
                    None => drift.push("sparrow provider route removed from cordis.patch.yml".into()),
                }
            }
            if let Some(exp_model) = rec.expected.get("agent-default-model.model").and_then(Value::as_str) {
                match blocks.iter().find(|b| b.id.as_deref() == Some("agent-default-model")).and_then(|b| extract_default_model(&b.text)) {
                    Some((prov, model)) if prov == PROVIDER_ROUTE && model == exp_model => {}
                    Some((prov, model)) => drift.push(format!("agent-default-model changed (got {prov}/{model})")),
                    None => drift.push("agent-default-model removed".into()),
                }
            }
        }
        Err(_) => drift.push("cordis.patch.yml is missing or unreadable".into()),
    }

    let home = infer_home_from_patch_path(&rec.config_path);
    if let Some(exp_hash) = rec.expected_hashes.get("env.SPARROW_GATEWAY_KEY") {
        match std::fs::read_to_string(home.join(".env")).ok().and_then(|s| get_env_value(&s, KEY_ENV_NAME)) {
            Some(actual) if hash_secret(&actual) == *exp_hash => {}
            Some(_) => drift.push(".env SPARROW_GATEWAY_KEY was modified".into()),
            None => drift.push(".env SPARROW_GATEWAY_KEY was removed".into()),
        }
    }
    if let Some(exp_hash) = rec.expected_hashes.get("credentials.SPARROW_GATEWAY_KEY") {
        match std::fs::read_to_string(home.join(".credentials.yaml")).ok().and_then(|s| get_cred_ref(&s, KEY_ENV_NAME)) {
            Some(actual) if hash_secret(&actual) == *exp_hash => {}
            Some(_) => drift.push(".credentials.yaml SPARROW_GATEWAY_KEY was modified".into()),
            None => drift.push(".credentials.yaml SPARROW_GATEWAY_KEY was removed".into()),
        }
    }

    let mut st = AgentStatus::disconnected_builtin(kind, rec.config_path.clone(), installed);
    st.state = if drift.is_empty() { WireState::Connected } else { WireState::Drifted };
    st.gateway_url = Some(rec.gateway_url.clone());
    st.model = rec.model.clone();
    st.drift_reasons = drift;
    st
}
