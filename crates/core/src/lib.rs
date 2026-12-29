//! Configuration model, account pool state machine, routing groups and the
//! shared [`Engine`] used by the server.

pub mod config;
pub mod import;
pub mod pool;
pub mod router;

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

pub use config::{AccountConfig, Config, GroupConfig, GroupMember, PluginConfig, PluginKind, ProviderConfig, ServerConfig, Strategy};
pub use pool::{AccountKey, AccountStatus, Pool};
pub use router::{Candidate, Router, Seat, StrategyResolver};

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("config error: {0}")]
    Config(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("unknown model: {0}")]
    UnknownModel(String),
    #[error("no usable account for model: {0}")]
    NoCandidates(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
}

/// Shared runtime: current config snapshot, account pool and router.
pub struct Engine {
    config: RwLock<Arc<Config>>,
    path: Option<PathBuf>,
    pub pool: Pool,
    pub router: Router,
}

impl Engine {
    pub fn new(config: Config, path: Option<PathBuf>) -> Self {
        Engine { config: RwLock::new(Arc::new(config)), path, pool: Pool::new(), router: Router::new() }
    }

    pub fn config(&self) -> Arc<Config> {
        match self.config.read() {
            Ok(g) => g.clone(),
            Err(p) => p.into_inner().clone(),
        }
    }

    pub fn path(&self) -> Option<&PathBuf> {
        self.path.as_ref()
    }

    pub fn plan(&self, model: &str) -> Result<Vec<Candidate>, CoreError> {
        self.router.plan(&self.config(), &self.pool, model)
    }

    pub fn plan_with(&self, model: &str, resolver: Option<&dyn StrategyResolver>) -> Result<Vec<Candidate>, CoreError> {
        self.router.plan_with(&self.config(), &self.pool, model, resolver)
    }

    /// Apply a mutation to a copy of the config, validate, persist, then swap.
    pub fn update<R>(&self, f: impl FnOnce(&mut Config) -> Result<R, CoreError>) -> Result<R, CoreError> {
        let mut guard = match self.config.write() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let mut next = (**guard).clone();
        let r = f(&mut next)?;
        next.validate()?;
        if let Some(p) = &self.path {
            config::save(p, &next)?;
        }
        *guard = Arc::new(next);
        Ok(r)
    }

    pub fn reload(&self) -> Result<(), CoreError> {
        let Some(p) = &self.path else { return Ok(()) };
        let next = config::load(p)?;
        let mut guard = match self.config.write() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        *guard = Arc::new(next);
        Ok(())
    }
}
