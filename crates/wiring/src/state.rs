//! Backup & wiring state manifest (`~/.config/sparrow/wiring.json`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::WiringError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WiredRecord {
    pub agent: String,
    pub config_path: PathBuf,
    pub gateway_url: String,
    #[serde(default)]
    pub model: Option<String>,
    /// Expected field values (secrets stored as `sha256:...` in `expected_hashes`).
    #[serde(default)]
    pub expected: BTreeMap<String, Value>,
    /// SHA-256 hex hashes of expected secret values (so raw API keys are never persisted in the manifest).
    #[serde(default)]
    pub expected_hashes: BTreeMap<String, String>,
    /// Original values before Sparrow first wired this agent (`None` = key was absent).
    #[serde(default)]
    pub previous: BTreeMap<String, Option<Value>>,
    /// Raw TOML snippet of `[model_providers.sparrow]` if the user previously owned one.
    #[serde(default)]
    pub previous_toml_table: Option<String>,
    /// Raw previous file content or YAML block snippet (used by custom `text` agents & DSH/DS-Bot).
    #[serde(default)]
    pub previous_raw_content: Option<String>,
    /// Expected marker/text snapshot returned by custom `text` connect hook for drift checking.
    #[serde(default)]
    pub expected_text: Option<String>,
    /// Tracked companion files (e.g. DSH `.env` / `.credentials.yaml` original entries).
    #[serde(default)]
    pub extra_files: BTreeMap<String, Option<String>>,
    /// Parent objects/tables created by Sparrow so `disconnect` can remove them if empty.
    #[serde(default)]
    pub created_parents: Vec<String>,
    pub file_existed: bool,
    pub wired_at_unix: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(default)]
    pub records: BTreeMap<String, WiredRecord>,
}

impl Manifest {
    pub fn load(path: &Path) -> Result<Self, WiringError> {
        match std::fs::read_to_string(path) {
            Ok(s) => serde_json::from_str(&s).map_err(|e| WiringError::Parse(format!("invalid wiring manifest: {e}"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(WiringError::Io(e)),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), WiringError> {
        let data = serde_json::to_vec_pretty(self).map_err(|e| WiringError::Parse(e.to_string()))?;
        sparrow_core::config::write_atomic(path, &data).map_err(|e| WiringError::Config(e.to_string()))
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn hash_secret(secret: &str) -> String {
    let mut h = Sha256::new();
    h.update(secret.as_bytes());
    let digest = h.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn default_manifest_path() -> PathBuf {
    sparrow_core::config::default_path()
        .parent()
        .map(|p| p.join("wiring.json"))
        .unwrap_or_else(|| PathBuf::from("wiring.json"))
}
