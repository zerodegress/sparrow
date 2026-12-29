//! HTTP server: LLM gateway endpoints, Management API (TCP + optional UDS),
//! and embedded Web UI.

pub mod gateway;
pub mod mgmt;
pub mod upstream;
pub mod web;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use axum::Router;
use axum::routing::{delete, get, post, put};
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
        .route("/plugins/{id}", put(mgmt::update_plugin).delete(mgmt::delete_plugin))
        .route("/strategies", get(mgmt::list_strategies))
        .route("/sidecar", get(mgmt::sidecar_status))
        .route("/sidecar/providers", post(mgmt::sidecar_providers))
        .route("/sidecar/auth/apikey", post(mgmt::sidecar_set_apikey))
        .route("/sidecar/auth/authorize", post(mgmt::sidecar_authorize))
        .route("/sidecar/auth/callback", post(mgmt::sidecar_callback))
        .route("/sidecar/auth/{provider}/{account}", delete(mgmt::sidecar_remove_auth))
        .route("/wiring", get(mgmt::list_wiring))
        .route("/wiring/{agent}/connect", post(mgmt::connect_wiring))
        .route("/wiring/{agent}/disconnect", post(mgmt::disconnect_wiring))
        .route("/test", post(mgmt::test_connectivity))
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
        .fallback(web::static_handler)
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(state)
}

#[cfg(unix)]
pub fn bind_uds(sock_path: &Path) -> anyhow::Result<tokio::net::UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(parent) = sock_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    if sock_path.exists() {
        let _ = std::fs::remove_file(sock_path);
    }
    let listener = tokio::net::UnixListener::bind(sock_path)?;
    let _ = std::fs::set_permissions(sock_path, std::fs::Permissions::from_mode(0o600));
    Ok(listener)
}

#[cfg(unix)]
pub async fn serve_uds(state: Arc<AppState>, sock_path: &Path, shutdown: impl std::future::Future<Output = ()> + Send + 'static) -> anyhow::Result<()> {
    let listener = bind_uds(sock_path)?;
    tracing::info!("sparrow management UDS listening on unix://{}", sock_path.display());
    let app = router(state);
    let res = axum::serve(listener, app).with_graceful_shutdown(shutdown).await;
    let _ = std::fs::remove_file(sock_path);
    res?;
    Ok(())
}

pub async fn serve(engine: Arc<Engine>, listen: &str) -> anyhow::Result<()> {
    let uds_path = engine.config().server.uds_path.clone().filter(|s| !s.trim().is_empty());
    let state = AppState::new(engine)?;
    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!("sparrow listening on http://{}", listener.local_addr()?);

    #[cfg(unix)]
    let uds_task = if let Some(ref raw) = uds_path {
        let sock = std::path::PathBuf::from(raw);
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let st = state.clone();
        let handle = tokio::spawn(async move {
            let _ = serve_uds(st, &sock, async move {
                let _ = rx.await;
            })
            .await;
        });
        Some((tx, handle))
    } else {
        None
    };

    #[cfg(not(unix))]
    if uds_path.is_some() {
        tracing::warn!("uds_path is ignored on non-Unix platforms");
    }

    let tcp_res = axum::serve(listener, router(state.clone()))
        .with_graceful_shutdown(shutdown_signal())
        .await;

    #[cfg(unix)]
    if let Some((tx, handle)) = uds_task {
        let _ = tx.send(());
        let _ = handle.await;
    }

    state.plugins.sidecar.shutdown().await;
    tcp_res?;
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
