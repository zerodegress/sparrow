//! Format-preserving surgical agent configuration wiring, drift detection, and
//! one-click restore (`disconnect`).

pub mod agents;
pub mod jsonc;
pub mod state;

use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use state::{Manifest, WiredRecord, default_manifest_path};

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
}

impl AgentKind {
    pub const ALL: [AgentKind; 3] = [AgentKind::Claude, AgentKind::Codex, AgentKind::OpenCode];

    pub fn as_str(self) -> &'static str {
        match self {
            AgentKind::Claude => "claude",
            AgentKind::Codex => "codex",
            AgentKind::OpenCode => "opencode",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            AgentKind::Claude => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::OpenCode => "OpenCode",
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
    pub agent: AgentKind,
    pub config_path: PathBuf,
    pub installed: bool,
    pub state: WireState,
    pub gateway_url: Option<String>,
    pub model: Option<String>,
    pub drift_reasons: Vec<String>,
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
        let manifest = Manifest::load(&self.manifest_path)?;
        let out = AgentKind::ALL
            .into_iter()
            .map(|a| {
                let rec = manifest.records.get(a.as_str());
                let path = rec.map(|r| r.config_path.clone()).unwrap_or_else(|| agents::default_config_path(a));
                agents::status(a, &path, rec)
            })
            .collect();
        Ok(out)
    }
}

impl Default for WiringManager {
    fn default() -> Self {
        Self::new()
    }
}
