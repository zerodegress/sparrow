//! Configuration schema, persistence and validation.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use sparrow_protocol::Protocol;

use crate::CoreError;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Strategy {
    #[default]
    Order,
    Rotate,
    Weight,
    Usage,
    /// Custom plugin strategy formatted as `<plugin>/<name>`.
    Custom(String),
}

/// Validates Magpie-compatible plugin routing strategy names (`<plugin>/<name>`).
pub fn is_valid_custom_strategy(s: &str) -> bool {
    let Some((prefix, name)) = s.split_once('/') else {
        return false;
    };
    if prefix.is_empty() || name.is_empty() || name.contains('/') {
        return false;
    }
    let valid_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    prefix.chars().all(valid_char)
        && name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && name.chars().all(valid_char)
}

impl fmt::Display for Strategy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Strategy::Order => f.write_str("order"),
            Strategy::Rotate => f.write_str("rotate"),
            Strategy::Weight => f.write_str("weight"),
            Strategy::Usage => f.write_str("usage"),
            Strategy::Custom(s) => f.write_str(s),
        }
    }
}

impl FromStr for Strategy {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "order" => Ok(Strategy::Order),
            "rotate" => Ok(Strategy::Rotate),
            "weight" => Ok(Strategy::Weight),
            "usage" => Ok(Strategy::Usage),
            other if is_valid_custom_strategy(other) => Ok(Strategy::Custom(other.to_string())),
            _ => Err("expected order | rotate | weight | usage | <plugin>/<name>".into()),
        }
    }
}

impl Serialize for Strategy {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Strategy {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Strategy::from_str(&s).map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub listen: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uds_path: Option<String>,
    pub admin_token: String,
    pub api_keys: Vec<String>,
    pub first_byte_timeout_secs: u64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        ServerConfig {
            listen: "127.0.0.1:8787".into(),
            uds_path: None,
            admin_token: String::new(),
            api_keys: vec![],
            first_byte_timeout_secs: 60,
        }
    }
}

fn yes() -> bool {
    true
}
fn one() -> u32 {
    1
}
fn sixty() -> u64 {
    60
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountConfig {
    pub id: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "one")]
    pub weight: u32,
    #[serde(default = "yes")]
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub id: String,
    pub protocol: Protocol,
    pub base_url: String,
    /// When set, requests are dispatched through this OpenCode sidecar plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub account_strategy: Strategy,
    #[serde(default = "sixty")]
    pub cooldown_secs: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub accounts: Vec<AccountConfig>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupMember {
    pub provider: String,
    pub model: String,
    #[serde(default = "one")]
    pub weight: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupConfig {
    pub id: String,
    #[serde(default)]
    pub strategy: Strategy,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub members: Vec<GroupMember>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginKind {
    #[default]
    Auto,
    Middleware,
    Provider,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginConfig {
    pub id: String,
    pub path: String,
    #[serde(default)]
    pub kind: PluginKind,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub options: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub server: ServerConfig,
    pub providers: Vec<ProviderConfig>,
    pub groups: Vec<GroupConfig>,
    pub plugins: Vec<PluginConfig>,
}

impl Config {
    pub fn provider(&self, id: &str) -> Option<&ProviderConfig> {
        self.providers.iter().find(|p| p.id == id)
    }

    pub fn group(&self, id: &str) -> Option<&GroupConfig> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn plugin(&self, id: &str) -> Option<&PluginConfig> {
        self.plugins.iter().find(|p| p.id == id)
    }

    pub fn parse(s: &str) -> Result<Self, CoreError> {
        let c: Config = toml::from_str(s).map_err(|e| CoreError::Config(e.to_string()))?;
        c.validate()?;
        Ok(c)
    }

    pub fn to_toml(&self) -> Result<String, CoreError> {
        toml::to_string_pretty(self).map_err(|e| CoreError::Config(e.to_string()))
    }

    pub fn validate(&self) -> Result<(), CoreError> {
        let mut seen = HashSet::new();
        for p in &self.providers {
            if p.id.is_empty() || p.id.contains('/') {
                return Err(CoreError::Config(format!("invalid provider id {:?}", p.id)));
            }
            if !seen.insert(p.id.as_str()) {
                return Err(CoreError::Config(format!("duplicate provider id {:?}", p.id)));
            }
            let mut acc = HashSet::new();
            for a in &p.accounts {
                if !acc.insert(a.id.as_str()) {
                    return Err(CoreError::Config(format!("duplicate account {:?} in provider {:?}", a.id, p.id)));
                }
            }
        }
        let mut gseen = HashSet::new();
        for g in &self.groups {
            if g.id.is_empty() || !gseen.insert(g.id.as_str()) {
                return Err(CoreError::Config(format!("invalid or duplicate group id {:?}", g.id)));
            }
            for m in &g.members {
                if self.provider(&m.provider).is_none() {
                    return Err(CoreError::Config(format!("group {:?} references unknown provider {:?}", g.id, m.provider)));
                }
            }
        }
        let mut pseen = HashSet::new();
        for pl in &self.plugins {
            if pl.id.is_empty() || pl.id.contains('/') {
                return Err(CoreError::Config(format!("invalid plugin id {:?}", pl.id)));
            }
            if !pseen.insert(pl.id.as_str()) {
                return Err(CoreError::Config(format!("duplicate plugin id {:?}", pl.id)));
            }
            if pl.path.trim().is_empty() {
                return Err(CoreError::Config(format!("plugin {:?} has empty path", pl.id)));
            }
        }
        Ok(())
    }

    /// Fill in missing secrets (admin token). Returns true if something changed.
    pub fn ensure_defaults(&mut self) -> bool {
        if self.server.admin_token.is_empty() {
            self.server.admin_token = format!("sp-admin-{}", random_hex(24));
            return true;
        }
        false
    }

    /// Copy of the config with secrets masked, for API output.
    pub fn redacted(&self) -> Config {
        let mut c = self.clone();
        c.server.admin_token = mask(&c.server.admin_token);
        c.server.api_keys = c.server.api_keys.iter().map(|k| mask(k)).collect();
        for p in &mut c.providers {
            for a in &mut p.accounts {
                a.api_key = mask(&a.api_key);
            }
        }
        c
    }
}

pub fn mask(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    let n = s.chars().count();
    if n <= 8 {
        return "****".into();
    }
    let head: String = s.chars().take(4).collect();
    let tail: String = s.chars().skip(n - 4).collect();
    format!("{head}…{tail}")
}

pub fn is_masked(s: &str) -> bool {
    s == "****" || s.contains('…')
}

pub fn random_hex(bytes: usize) -> String {
    use std::io::Read;
    let mut buf = vec![0u8; bytes];
    let ok = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut buf)).is_ok();
    if !ok {
        let mut r = crate::router::Rng::seeded();
        buf.iter_mut().for_each(|b| *b = r.next_u64() as u8);
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn default_path() -> PathBuf {
    if let Ok(p) = std::env::var("SPARROW_CONFIG") {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("sparrow").join("config.toml")
}

/// Load a config; a missing file yields the default config.
pub fn load(path: &Path) -> Result<Config, CoreError> {
    match std::fs::read_to_string(path) {
        Ok(s) => Config::parse(&s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(CoreError::Io(e)),
    }
}

/// Atomically persist (temp file in same dir + rename).
pub fn save(path: &Path, cfg: &Config) -> Result<(), CoreError> {
    cfg.validate()?;
    let body = cfg.to_toml()?;
    write_atomic(path, body.as_bytes())
}

pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), CoreError> {
    write_atomic_with_mode(path, data, false)
}

/// Atomically write a file, preserving the existing file's mode bits on Unix
/// (or defaulting to `0o600` if the file did not previously exist).
pub fn write_atomic_preserving_mode(path: &Path, data: &[u8]) -> Result<(), CoreError> {
    write_atomic_with_mode(path, data, true)
}

fn write_atomic_with_mode(path: &Path, data: &[u8], preserve_mode: bool) -> Result<(), CoreError> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "config".into());
    let tmp = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = if preserve_mode {
            std::fs::metadata(path).map(|m| m.permissions()).unwrap_or_else(|_| std::fs::Permissions::from_mode(0o600))
        } else {
            std::fs::Permissions::from_mode(0o600)
        };
        let _ = std::fs::set_permissions(&tmp, perms);
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_roundtrip() {
        let src = r#"
[server]
listen = "0.0.0.0:9000"

[[providers]]
id = "oa"
protocol = "openai_chat"
base_url = "https://api.openai.com/v1"
models = ["gpt-4.1"]
account_strategy = "my-plugin/fast"
  [[providers.accounts]]
  id = "a"
  api_key = "sk-123456789"

[[groups]]
id = "g"
strategy = "rotate"
  [[groups.members]]
  provider = "oa"
  model = "gpt-4.1"

[[plugins]]
id = "my-plugin"
path = "/tmp/my.middleware.js"
enabled = true
[plugins.options]
mode = "strict"
retries = 2
nested = { flag = true }
"#;
        let c = Config::parse(src).expect("parse");
        assert_eq!(c.server.listen, "0.0.0.0:9000");
        assert_eq!(c.providers[0].accounts[0].weight, 1);
        assert_eq!(c.providers[0].account_strategy, Strategy::Custom("my-plugin/fast".into()));
        assert_eq!(c.groups[0].strategy, Strategy::Rotate);
        assert_eq!(c.plugins.len(), 1);
        assert_eq!(c.plugins[0].options["nested"]["flag"], serde_json::json!(true));
        let again = Config::parse(&c.to_toml().expect("toml")).expect("reparse");
        assert_eq!(c, again);
        assert_eq!(c.redacted().providers[0].accounts[0].api_key, "sk-1…6789");
    }

    #[test]
    fn rejects_dangling_group_member() {
        let src = r#"
[[groups]]
id = "g"
  [[groups.members]]
  provider = "nope"
  model = "m"
"#;
        assert!(Config::parse(src).is_err());
    }

    #[test]
    fn validates_strategy_names() {
        assert!(Strategy::from_str("order").is_ok());
        assert!(Strategy::from_str("my-plugin/fast_v2.1").is_ok());
        assert!(Strategy::from_str("bad/").is_err());
        assert!(Strategy::from_str("/bad").is_err());
        assert!(Strategy::from_str("a/b/c").is_err());
        assert!(Strategy::from_str("unknown").is_err());
    }

    #[test]
    fn roundtrips_m3_fields() {
        let src = r#"
[server]
listen = "127.0.0.1:8787"
uds_path = "/tmp/sparrow.sock"

[[providers]]
id = "sub"
protocol = "openai_chat"
base_url = "https://example.com/v1"
plugin = "mock-sub"
models = ["m1"]
  [[providers.accounts]]
  id = "default"

[[plugins]]
id = "mock-sub"
path = "/opt/mock-sub"
kind = "provider"
enabled = true
"#;
        let c = Config::parse(src).expect("parse");
        assert_eq!(c.server.uds_path.as_deref(), Some("/tmp/sparrow.sock"));
        assert_eq!(c.providers[0].plugin.as_deref(), Some("mock-sub"));
        assert_eq!(c.plugins[0].kind, PluginKind::Provider);
        let again = Config::parse(&c.to_toml().expect("toml")).expect("reparse");
        assert_eq!(c, again);
    }
}
