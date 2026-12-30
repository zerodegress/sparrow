//! Format-preserving surgical agent configuration wiring, drift detection, and
//! one-click restore (`disconnect`).

pub mod agents;
pub mod custom;
pub mod dsh;
pub mod jsonc;
pub mod state;

use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use state::{Manifest, WiredRecord, default_manifest_path};

pub use custom::{CustomAgentFields, CustomAgentFormat, CustomAgentHooks, CustomAgentSpec};

#[derive(Debug, thiserror::Error)]
pub enum WiringError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("config error: {0}")]
    Config(String),
    #[error("unknown agent: {0}")]
    UnknownAgent(String),
    #[error("agent {0} is not currently wired")]
    NotWired(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    Claude,
    Codex,
    OpenCode,
    Dsh,
    #[serde(rename = "ds-bot")]
    DsBot,
}

impl AgentKind {
    pub const ALL: [AgentKind; 5] = [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::OpenCode,
        AgentKind::Dsh,
        AgentKind::DsBot,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AgentKind::Claude => "claude",
            AgentKind::Codex => "codex",
            AgentKind::OpenCode => "opencode",
            AgentKind::Dsh => "dsh",
            AgentKind::DsBot => "ds-bot",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            AgentKind::Claude => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::OpenCode => "OpenCode",
            AgentKind::Dsh => "DeepSeek Harness",
            AgentKind::DsBot => "DS Bot",
        }
    }

    pub fn color_hex(self) -> &'static str {
        match self {
            AgentKind::Claude => "#d97757",
            AgentKind::Codex => "#3b82f6",
            AgentKind::OpenCode => "#52525b",
            AgentKind::Dsh => "#4d6bfe",
            AgentKind::DsBot => "#2563eb",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            AgentKind::Claude => "C",
            AgentKind::Codex => ">_",
            AgentKind::OpenCode => "OC",
            AgentKind::Dsh => "DH",
            AgentKind::DsBot => "DB",
        }
    }
}

impl fmt::Display for AgentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AgentKind {
    type Err = WiringError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "claude" | "cc" | "claude-code" => Ok(AgentKind::Claude),
            "codex" => Ok(AgentKind::Codex),
            "opencode" | "oc" => Ok(AgentKind::OpenCode),
            "dsh" | "deepseek-harness" => Ok(AgentKind::Dsh),
            "ds-bot" | "dsbot" | "deepseek-bot" => Ok(AgentKind::DsBot),
            other => Err(WiringError::UnknownAgent(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WireState {
    Disconnected,
    Connected,
    Drifted,
}

impl fmt::Display for WireState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WireState::Disconnected => f.write_str("disconnected"),
            WireState::Connected => f.write_str("connected"),
            WireState::Drifted => f.write_str("drifted"),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ConnectOptions {
    pub gateway_url: String,
    pub api_key: Option<String>,
    pub model: Option<String>,
    pub small_model: Option<String>,
    pub sonnet: Option<String>,
    pub opus: Option<String>,
    pub haiku: Option<String>,
    pub available_models: Vec<String>,
    pub config_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentStatus {
    pub agent: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glyph: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    pub config_path: PathBuf,
    pub installed: bool,
    pub state: WireState,
    pub gateway_url: Option<String>,
    pub model: Option<String>,
    pub drift_reasons: Vec<String>,
}

impl AgentStatus {
    pub(crate) fn disconnected_builtin(agent: AgentKind, config_path: PathBuf, installed: bool) -> Self {
        Self {
            agent: agent.as_str().to_string(),
            name: agent.display_name().to_string(),
            description: None,
            color: Some(agent.color_hex().to_string()),
            glyph: Some(agent.glyph().to_string()),
            plugin: None,
            config_path,
            installed,
            state: WireState::Disconnected,
            gateway_url: None,
            model: None,
            drift_reasons: Vec::new(),
        }
    }
}

pub struct WiringManager {
    manifest_path: PathBuf,
}

impl WiringManager {
    pub fn new() -> Self {
        Self { manifest_path: default_manifest_path() }
    }

    pub fn with_manifest_path(manifest_path: PathBuf) -> Self {
        Self { manifest_path }
    }

    pub fn connect(&self, agent: AgentKind, opts: &ConnectOptions) -> Result<AgentStatus, WiringError> {
        let mut manifest = Manifest::load(&self.manifest_path)?;
        let key = agent.as_str().to_string();
        let existing = manifest.records.get(&key);
        let path = opts
            .config_path
            .clone()
            .or_else(|| existing.map(|r| r.config_path.clone()))
            .unwrap_or_else(|| agents::default_config_path(agent));
        let rec: WiredRecord = agents::connect(agent, &path, opts, existing)?;
        let st = agents::status(agent, &path, Some(&rec));
        manifest.records.insert(key, rec);
        manifest.save(&self.manifest_path)?;
        Ok(st)
    }

    pub fn disconnect(&self, agent: AgentKind, config_path: Option<&Path>) -> Result<AgentStatus, WiringError> {
        let mut manifest = Manifest::load(&self.manifest_path)?;
        let key = agent.as_str().to_string();
        let Some(mut rec) = manifest.records.remove(&key) else {
            return Err(WiringError::NotWired(agent.as_str().into()));
        };
        if let Some(p) = config_path {
            rec.config_path = p.to_path_buf();
        }
        agents::disconnect(&rec)?;
        manifest.save(&self.manifest_path)?;
        Ok(agents::status(agent, &rec.config_path, None))
    }

    pub fn status(&self, agent: AgentKind, config_path: Option<&Path>) -> Result<AgentStatus, WiringError> {
        let manifest = Manifest::load(&self.manifest_path)?;
        let rec = manifest.records.get(agent.as_str());
        let path = config_path
            .map(Path::to_path_buf)
            .or_else(|| rec.map(|r| r.config_path.clone()))
            .unwrap_or_else(|| agents::default_config_path(agent));
        Ok(agents::status(agent, &path, rec))
    }

    pub fn status_all(&self) -> Result<Vec<AgentStatus>, WiringError> {
        self.status_all_with_custom(&[], None)
    }

    pub fn connect_custom(
        &self,
        spec: &CustomAgentSpec,
        opts: &ConnectOptions,
        hooks: Option<&dyn CustomAgentHooks>,
    ) -> Result<AgentStatus, WiringError> {
        let mut manifest = Manifest::load(&self.manifest_path)?;
        let existing = manifest.records.get(&spec.id);
        let path = opts
            .config_path
            .clone()
            .or_else(|| existing.map(|r| r.config_path.clone()))
            .unwrap_or_else(|| custom::resolve_config_path(spec));
        let rec = custom::connect(spec, &path, opts, existing, hooks)?;
        let st = custom::status(spec, &path, Some(&rec), hooks);
        manifest.records.insert(spec.id.clone(), rec);
        manifest.save(&self.manifest_path)?;
        Ok(st)
    }

    pub fn disconnect_custom(
        &self,
        spec: &CustomAgentSpec,
        config_path: Option<&Path>,
        hooks: Option<&dyn CustomAgentHooks>,
    ) -> Result<AgentStatus, WiringError> {
        let mut manifest = Manifest::load(&self.manifest_path)?;
        let Some(mut rec) = manifest.records.remove(&spec.id) else {
            return Err(WiringError::NotWired(spec.id.clone()));
        };
        if let Some(p) = config_path {
            rec.config_path = p.to_path_buf();
        }
        custom::disconnect(spec, &rec, hooks)?;
        manifest.save(&self.manifest_path)?;
        Ok(custom::status(spec, &rec.config_path, None, hooks))
    }

    pub fn status_custom(
        &self,
        spec: &CustomAgentSpec,
        config_path: Option<&Path>,
        hooks: Option<&dyn CustomAgentHooks>,
    ) -> Result<AgentStatus, WiringError> {
        let manifest = Manifest::load(&self.manifest_path)?;
        let rec = manifest.records.get(&spec.id);
        let path = config_path
            .map(Path::to_path_buf)
            .or_else(|| rec.map(|r| r.config_path.clone()))
            .unwrap_or_else(|| custom::resolve_config_path(spec));
        Ok(custom::status(spec, &path, rec, hooks))
    }

    pub fn status_all_with_custom(
        &self,
        specs: &[CustomAgentSpec],
        hooks: Option<&dyn CustomAgentHooks>,
    ) -> Result<Vec<AgentStatus>, WiringError> {
        let manifest = Manifest::load(&self.manifest_path)?;
        let mut out: Vec<AgentStatus> = AgentKind::ALL
            .into_iter()
            .map(|a| {
                let rec = manifest.records.get(a.as_str());
                let path = rec.map(|r| r.config_path.clone()).unwrap_or_else(|| agents::default_config_path(a));
                agents::status(a, &path, rec)
            })
            .collect();
        for spec in specs {
            let rec = manifest.records.get(&spec.id);
            let path = rec.map(|r| r.config_path.clone()).unwrap_or_else(|| custom::resolve_config_path(spec));
            out.push(custom::status(spec, &path, rec, hooks));
        }
        Ok(out)
    }
}

impl Default for WiringManager {
    fn default() -> Self {
        Self::new()
    }
}
