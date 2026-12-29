//! HTTP server: LLM gateway endpoints and the Management API.

pub mod gateway;
pub mod mgmt;
pub mod upstream;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use axum::Router;
use axum::routing::{get, post};
use serde::Serialize;
use sparrow_core::{Candidate, Engine};
use sparrow_plugin_runtime::PluginManager;
use tokio::sync::broadcast;

/// Live event pushed to `/api/v1/events`.
#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub model: String,
    pub provider: String,
    pub account: String,
    pub upstream_model: String,
    pub status: u16,
    pub ms: u64,
    pub failed_before: Vec<String>,
}

impl Event {
    pub fn request(model: &str, c: &Candidate, status: u16, ms: u64, tried: &[String]) -> Self {
        Event {
            model: model.into(),
            provider: c.provider.id.clone(),
            account: c.account.id.clone(),
            upstream_model: c.model.clone(),
            status,
            ms,
            failed_before: tried.to_vec(),
        }
    }
}

pub struct AppState {
    pub engine: Arc<Engine>,
    pub plugins: Arc<PluginManager>,
    pub http: reqwest::Client,
    pub events: broadcast::Sender<Event>,
    pub started: Instant,
    pub requests: AtomicU64,
}

impl AppState {
    pub fn new(engine: Arc<Engine>) -> anyhow::Result<Arc<Self>> {
        let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(15)).pool_idle_timeout(Duration::from_secs(90)).build()?;
        let (events, _) = broadcast::channel(256);
        let config_dir = engine.path().and_then(|p| p.parent().map(|d| d.to_path_buf()));
        let plugins = Arc::new(PluginManager::new(config_dir));
        plugins.reload(&engine.config().plugins);
        Ok(Arc::new(AppState { engine, plugins, http, events, started: Instant::now(), requests: AtomicU64::new(0) }))
    }

    pub fn emit(&self, ev: Event) {
        self.requests.fetch_add(1, Ordering::Relaxed);
        let _ = self.events.send(ev);
    }
}

pub fn router(state: Arc<AppState>) -> Router {
    let api = Router::new()
        .route("/status", get(mgmt::status))
        .route("/config", get(mgmt::config))
        .route("/config/reload", post(mgmt::reload))
        .route("/providers", get(mgmt::list_providers).post(mgmt::create_provider))
        .route("/providers/{id}", get(mgmt::get_provider).put(mgmt::update_provider).delete(mgmt::delete_provider))
        .route("/groups", get(mgmt::list_groups).post(mgmt::create_group))
        .route("/groups/{id}", get(mgmt::get_group).put(mgmt::update_group).delete(mgmt::delete_group))
        .route("/plugins", get(mgmt::list_plugins).post(mgmt::create_plugin))
        .route("/plugins/{id}", axum::routing::put(mgmt::update_plugin).delete(mgmt::delete_plugin))
        .route("/strategies", get(mgmt::list_strategies))
        .route("/accounts", get(mgmt::accounts))
        .route("/accounts/{provider}/{account}/reset", post(mgmt::reset_account))
        .route("/models", get(mgmt::models))
        .route("/route/{*model}", get(mgmt::route))
        .route("/events", get(mgmt::events))
        .layer(axum::middleware::from_fn_with_state(state.clone(), mgmt::auth));

    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/v1/chat/completions", post(gateway::chat))
        .route("/chat/completions", post(gateway::chat))
        .route("/v1/responses", post(gateway::responses))
        .route("/responses", post(gateway::responses))
        .route("/v1/messages", post(gateway::messages))
        .route("/messages", post(gateway::messages))
        .route("/v1beta/models/{*model_action}", post(gateway::gemini))
        .route("/v1/models", get(gateway::list_models))
        .route("/models", get(gateway::list_models))
        .nest("/api/v1", api)
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(state)
}

pub async fn serve(engine: Arc<Engine>, listen: &str) -> anyhow::Result<()> {
    let state = AppState::new(engine)?;
    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!("sparrow listening on http://{}", listener.local_addr()?);
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

/// Resolves on Ctrl-C or SIGTERM (needed when running as PID 1 in containers).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    tracing::info!("shutting down");
}
