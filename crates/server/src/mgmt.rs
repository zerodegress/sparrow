//! Management API (`/api/v1/*`), shared by CLI, Web UI and GPUI.

use std::collections::HashMap;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::Stream;
use serde::Deserialize;
use serde_json::{Value, json};
use sparrow_core::config::is_masked;
use sparrow_core::{AccountConfig, CoreError, GroupConfig, PluginConfig, ProviderConfig, Router};
use sparrow_plugin_runtime::SidecarFetchRequest;
use sparrow_protocol::{self as proto, CanonicalRequest, Message, Part, Protocol, Role};
use sparrow_wiring::{AgentKind, ConnectOptions, WiringManager};

use crate::{AppState, upstream};

pub struct ApiError(StatusCode, String);

impl From<CoreError> for ApiError {
    fn from(e: CoreError) -> Self {
        let code = match &e {
            CoreError::NotFound(_) | CoreError::UnknownModel(_) => StatusCode::NOT_FOUND,
            CoreError::Conflict(_) => StatusCode::CONFLICT,
            CoreError::Config(_) => StatusCode::UNPROCESSABLE_ENTITY,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        ApiError(code, e.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

type ApiResult<T> = Result<Json<T>, ApiError>;

fn wiring_manager(s: &AppState) -> WiringManager {
    let manifest = s
        .engine
        .path()
        .and_then(|p| p.parent())
        .map(|d| d.join("wiring.json"))
        .unwrap_or_else(sparrow_wiring::state::default_manifest_path);
    WiringManager::with_manifest_path(manifest)
}

pub async fn auth(State(s): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let token = s.engine.config().server.admin_token.clone();
    let given = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim);
    if token.is_empty() || given == Some(token.as_str()) {
        next.run(req).await
    } else {
        ApiError(StatusCode::UNAUTHORIZED, "invalid admin token".into()).into_response()
    }
}

pub async fn status(State(s): State<Arc<AppState>>) -> Json<Value> {
    let cfg = s.engine.config();
    Json(json!({
        "name": "sparrow",
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_secs": s.started.elapsed().as_secs(),
        "listen": cfg.server.listen,
        "uds_path": cfg.server.uds_path,
        "config_path": s.engine.path().map(|p| p.display().to_string()),
        "providers": cfg.providers.len(),
        "groups": cfg.groups.len(),
        "plugins": cfg.plugins.len(),
        "sidecar_running": s.plugins.sidecar.is_running(),
        "requests_total": s.requests.load(std::sync::atomic::Ordering::Relaxed),
    }))
}

pub async fn list_providers(State(s): State<Arc<AppState>>) -> Json<Vec<ProviderConfig>> {
    Json(s.engine.config().redacted().providers)
}

pub async fn get_provider(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult<ProviderConfig> {
    s.engine.config().redacted().providers.into_iter().find(|p| p.id == id).map(Json).ok_or_else(|| CoreError::NotFound(id).into())
}

pub async fn create_provider(State(s): State<Arc<AppState>>, Json(p): Json<ProviderConfig>) -> Result<(StatusCode, Json<Value>), ApiError> {
    s.engine.update(|c| {
        if c.provider(&p.id).is_some() {
            return Err(CoreError::Conflict(format!("provider {} exists", p.id)));
        }
        c.providers.push(p.clone());
        Ok(())
    })?;
    Ok((StatusCode::CREATED, Json(json!({"id": p.id}))))
}

pub async fn update_provider(State(s): State<Arc<AppState>>, Path(id): Path<String>, Json(mut p): Json<ProviderConfig>) -> ApiResult<Value> {
    s.engine.update(|c| {
        let slot = c.providers.iter_mut().find(|x| x.id == id).ok_or_else(|| CoreError::NotFound(id.clone()))?;
        for a in &mut p.accounts {
            if is_masked(&a.api_key)
                && let Some(old) = slot.accounts.iter().find(|o| o.id == a.id)
            {
                a.api_key = old.api_key.clone();
            }
        }
        let renamed = p.id != id;
        *slot = p.clone();
        if renamed {
            for g in &mut c.groups {
                for m in &mut g.members {
                    if m.provider == id {
                        m.provider = p.id.clone();
                    }
                }
            }
        }
        Ok(())
    })?;
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_provider(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult<Value> {
    s.engine.update(|c| {
        if let Some(g) = c.groups.iter().find(|g| g.members.iter().any(|m| m.provider == id)) {
            return Err(CoreError::Conflict(format!("provider {id} is used by group {}", g.id)));
        }
        let n = c.providers.len();
        c.providers.retain(|p| p.id != id);
        if c.providers.len() == n {
            return Err(CoreError::NotFound(id.clone()));
        }
        Ok(())
    })?;
    Ok(Json(json!({"ok": true})))
}

pub async fn list_groups(State(s): State<Arc<AppState>>) -> Json<Vec<GroupConfig>> {
    Json(s.engine.config().groups.clone())
}

pub async fn get_group(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult<GroupConfig> {
    s.engine.config().group(&id).cloned().map(Json).ok_or_else(|| CoreError::NotFound(id).into())
}

pub async fn create_group(State(s): State<Arc<AppState>>, Json(g): Json<GroupConfig>) -> Result<(StatusCode, Json<Value>), ApiError> {
    s.engine.update(|c| {
        if c.group(&g.id).is_some() {
            return Err(CoreError::Conflict(format!("group {} exists", g.id)));
        }
        c.groups.push(g.clone());
        Ok(())
    })?;
    Ok((StatusCode::CREATED, Json(json!({"id": g.id, "model": format!("group/{}", g.id)}))))
}

pub async fn update_group(State(s): State<Arc<AppState>>, Path(id): Path<String>, Json(g): Json<GroupConfig>) -> ApiResult<Value> {
    s.engine.update(|c| {
        let slot = c.groups.iter_mut().find(|x| x.id == id).ok_or_else(|| CoreError::NotFound(id.clone()))?;
        *slot = g;
        Ok(())
    })?;
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_group(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult<Value> {
    s.engine.update(|c| {
        let n = c.groups.len();
        c.groups.retain(|g| g.id != id);
        if c.groups.len() == n {
            return Err(CoreError::NotFound(id.clone()));
        }
        Ok(())
    })?;
    Ok(Json(json!({"ok": true})))
}

pub async fn accounts(State(s): State<Arc<AppState>>) -> Json<Value> {
    let cfg = s.engine.config();
    let list: Vec<_> = cfg
        .providers
        .iter()
        .flat_map(|p| p.accounts.iter().map(move |a| (p, a)))
        .map(|(p, a)| s.engine.pool.status(&p.id, &a.id, p.enabled && a.enabled))
        .collect();
    Json(json!(list))
}

pub async fn reset_account(State(s): State<Arc<AppState>>, Path((provider, account)): Path<(String, String)>) -> Json<Value> {
    s.engine.pool.reset(&sparrow_core::AccountKey::new(&provider, &account));
    Json(json!({"ok": true}))
}

pub async fn models(State(s): State<Arc<AppState>>) -> Json<Value> {
    Json(json!(Router::models(&s.engine.config())))
}

pub async fn route(State(s): State<Arc<AppState>>, Path(model): Path<String>) -> ApiResult<Value> {
    let plan = s.engine.plan_with(&model, Some(s.plugins.as_ref()))?;
    let out: Vec<Value> = plan
        .iter()
        .map(|c| json!({"provider": c.provider.id, "account": c.account.id, "model": c.model, "protocol": c.provider.protocol}))
        .collect();
    Ok(Json(json!(out)))
}

pub async fn list_plugins(State(s): State<Arc<AppState>>) -> Json<Value> {
    Json(json!(s.plugins.statuses()))
}

pub async fn create_plugin(State(s): State<Arc<AppState>>, Json(p): Json<PluginConfig>) -> Result<(StatusCode, Json<Value>), ApiError> {
    s.engine.update(|c| {
        if c.plugin(&p.id).is_some() {
            return Err(CoreError::Conflict(format!("plugin {} exists", p.id)));
        }
        c.plugins.push(p.clone());
        Ok(())
    })?;
    s.plugins.reload(&s.engine.config().plugins);
    Ok((StatusCode::CREATED, Json(json!({"id": p.id}))))
}

pub async fn update_plugin(State(s): State<Arc<AppState>>, Path(id): Path<String>, Json(p): Json<PluginConfig>) -> ApiResult<Value> {
    s.engine.update(|c| {
        let slot = c.plugins.iter_mut().find(|x| x.id == id).ok_or_else(|| CoreError::NotFound(id.clone()))?;
        *slot = p;
        Ok(())
    })?;
    s.plugins.reload(&s.engine.config().plugins);
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_plugin(State(s): State<Arc<AppState>>, Path(id): Path<String>) -> ApiResult<Value> {
    s.engine.update(|c| {
        let n = c.plugins.len();
        c.plugins.retain(|p| p.id != id);
        if c.plugins.len() == n {
            return Err(CoreError::NotFound(id.clone()));
        }
        Ok(())
    })?;
    s.plugins.reload(&s.engine.config().plugins);
    Ok(Json(json!({"ok": true})))
}

pub async fn list_strategies(State(s): State<Arc<AppState>>) -> Json<Value> {
    Json(json!(s.plugins.strategies()))
}

// --- Bun Sidecar Management -------------------------------------------------

pub async fn sidecar_status(State(s): State<Arc<AppState>>) -> Json<Value> {
    Json(json!(s.plugins.sidecar.status()))
}

#[derive(Default, Deserialize)]
pub struct SidecarProvidersReq {
    #[serde(default)]
    pub sync: bool,
}

fn parse_sidecar_protocol(raw: &str) -> Protocol {
    match raw {
        "openai_responses" => Protocol::OpenaiResponses,
        "anthropic" => Protocol::Anthropic,
        "gemini" => Protocol::Gemini,
        _ => Protocol::OpenaiChat,
    }
}

pub async fn sidecar_providers(State(s): State<Arc<AppState>>, body: Option<Json<SidecarProvidersReq>>) -> ApiResult<Value> {
    let sync = body.map(|b| b.sync).unwrap_or(false);
    let providers = s.plugins.sidecar.list_providers().await.map_err(|e| ApiError(StatusCode::BAD_GATEWAY, e))?;
    if sync {
        let cloned = providers.clone();
        s.engine.update(|c| {
            for sp in cloned {
                let accounts: Vec<AccountConfig> = if sp.accounts.is_empty() {
                    vec![AccountConfig { id: "default".into(), api_key: String::new(), weight: 1, enabled: true }]
                } else {
                    sp.accounts
                        .into_iter()
                        .map(|a| AccountConfig { id: a.id, api_key: String::new(), weight: 1, enabled: true })
                        .collect()
                };
                let proto = parse_sidecar_protocol(&sp.protocol);
                if let Some(slot) = c.providers.iter_mut().find(|p| p.id == sp.id) {
                    slot.plugin = Some(sp.id.clone());
                    slot.protocol = proto;
                    if !sp.base_url.is_empty() {
                        slot.base_url = sp.base_url;
                    }
                    if !sp.models.is_empty() {
                        slot.models = sp.models;
                    }
                    slot.accounts = accounts;
                } else {
                    c.providers.push(ProviderConfig {
                        id: sp.id.clone(),
                        protocol: proto,
                        base_url: sp.base_url,
                        plugin: Some(sp.id),
                        models: sp.models,
                        account_strategy: Default::default(),
                        cooldown_secs: 60,
                        headers: Default::default(),
                        enabled: true,
                        accounts,
                    });
                }
            }
            Ok(())
        })?;
    }
    Ok(Json(json!({ "providers": providers })))
}

#[derive(Deserialize)]
pub struct SidecarApiKeyReq {
    pub provider: String,
    #[serde(default = "default_slot")]
    pub account: String,
    pub key: String,
}

fn default_slot() -> String {
    "default".into()
}

pub async fn sidecar_set_apikey(State(s): State<Arc<AppState>>, Json(req): Json<SidecarApiKeyReq>) -> ApiResult<Value> {
    let res = s
        .plugins
        .sidecar
        .set_api_key(&req.provider, &req.account, &req.key)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(res))
}

#[derive(Deserialize)]
pub struct SidecarAuthorizeReq {
    pub provider: String,
    #[serde(default)]
    pub method: usize,
    #[serde(default = "default_slot")]
    pub account: String,
    #[serde(default)]
    pub inputs: Value,
}

pub async fn sidecar_authorize(State(s): State<Arc<AppState>>, Json(req): Json<SidecarAuthorizeReq>) -> ApiResult<Value> {
    let res = s
        .plugins
        .sidecar
        .authorize(&req.provider, req.method, &req.account, req.inputs)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(res))
}

#[derive(Deserialize)]
pub struct SidecarCallbackReq {
    pub session: String,
    #[serde(default)]
    pub code: String,
}

pub async fn sidecar_callback(State(s): State<Arc<AppState>>, Json(req): Json<SidecarCallbackReq>) -> ApiResult<Value> {
    let res = s
        .plugins
        .sidecar
        .callback(&req.session, &req.code)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(res))
}

pub async fn sidecar_remove_auth(State(s): State<Arc<AppState>>, Path((provider, account)): Path<(String, String)>) -> ApiResult<Value> {
    let res = s
        .plugins
        .sidecar
        .remove_auth(&provider, &account)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(res))
}

// --- Agent Wiring -----------------------------------------------------------

pub async fn list_wiring(State(s): State<Arc<AppState>>) -> ApiResult<Value> {
    let mgr = wiring_manager(&s);
    let custom = s.plugins.custom_agents();
    let statuses = mgr
        .status_all_with_custom(&custom, Some(s.plugins.as_ref()))
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!(statuses)))
}

#[derive(Default, Deserialize)]
pub struct WireConnectReq {
    #[serde(default)]
    pub gateway_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub small_model: Option<String>,
    #[serde(default)]
    pub config_path: Option<PathBuf>,
}

pub async fn connect_wiring(State(s): State<Arc<AppState>>, Path(agent): Path<String>, body: Option<Json<WireConnectReq>>) -> ApiResult<Value> {
    let req = body.map(|b| b.0).unwrap_or_default();
    let cfg = s.engine.config();
    let gw = req.gateway_url.unwrap_or_else(|| format!("http://{}", cfg.server.listen.replace("0.0.0.0", "127.0.0.1")));
    let api_key = req.api_key.or_else(|| cfg.server.api_keys.first().cloned());
    let opts = ConnectOptions {
        gateway_url: gw,
        api_key,
        model: req.model,
        small_model: req.small_model,
        available_models: Router::models(&cfg),
        config_path: req.config_path,
        ..Default::default()
    };
    let mgr = wiring_manager(&s);
    let st = if let Ok(kind) = agent.parse::<AgentKind>() {
        mgr.connect(kind, &opts)
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    } else if let Some(spec) = s.plugins.find_custom_agent(&agent) {
        mgr.connect_custom(&spec, &opts, Some(s.plugins.as_ref()))
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    } else {
        return Err(ApiError(StatusCode::BAD_REQUEST, format!("unknown agent: {agent}")));
    };
    Ok(Json(json!(st)))
}

pub async fn disconnect_wiring(State(s): State<Arc<AppState>>, Path(agent): Path<String>) -> ApiResult<Value> {
    let mgr = wiring_manager(&s);
    let st = if let Ok(kind) = agent.parse::<AgentKind>() {
        mgr.disconnect(kind, None)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.to_string()))?
    } else if let Some(spec) = s.plugins.find_custom_agent(&agent) {
        mgr.disconnect_custom(&spec, None, Some(s.plugins.as_ref()))
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.to_string()))?
    } else {
        return Err(ApiError(StatusCode::BAD_REQUEST, format!("unknown agent: {agent}")));
    };
    Ok(Json(json!(st)))
}

// --- Connectivity Test ------------------------------------------------------

#[derive(Deserialize)]
pub struct TestReq {
    pub model: String,
    #[serde(default = "default_prompt")]
    pub prompt: String,
}

fn default_prompt() -> String {
    "Reply with ok.".into()
}

pub async fn test_connectivity(State(s): State<Arc<AppState>>, Json(req): Json<TestReq>) -> ApiResult<Value> {
    let candidates = s.engine.plan_with(&req.model, Some(s.plugins.as_ref()))?;
    let cand = candidates.into_iter().next().ok_or_else(|| CoreError::NoCandidates(req.model.clone()))?;
    let ir = CanonicalRequest {
        model: cand.model.clone(),
        messages: vec![Message { role: Role::User, content: vec![Part::text(req.prompt)] }],
        max_tokens: Some(16),
        stream: false,
        ..Default::default()
    };
    let payload = proto::encode_request(cand.provider.protocol, &ir);
    let url = upstream::url_for(&cand, false);
    let hdrs = upstream::headers_for(&cand, cand.provider.protocol, &axum::http::HeaderMap::new());
    let timeout = Duration::from_secs(s.engine.config().server.first_byte_timeout_secs.clamp(5, 30));
    let started = Instant::now();

    let result: Result<(u16, Vec<u8>), String> = if let Some(ref plugin_prov) = cand.provider.plugin {
        let mut hmap = HashMap::new();
        for (k, v) in &hdrs {
            if let Ok(vs) = v.to_str() {
                hmap.insert(k.to_string(), vs.to_string());
            }
        }
        match s
            .plugins
            .sidecar
            .fetch(
                SidecarFetchRequest {
                    provider: plugin_prov.clone(),
                    account: cand.account.id.clone(),
                    model: cand.model.clone(),
                    url,
                    method: "POST".into(),
                    headers: hmap,
                    body: Some(payload),
                },
                timeout,
            )
            .await
        {
            Ok((head, mut rx)) => {
                let mut buf = Vec::new();
                while let Some(item) = rx.recv().await {
                    if let Ok(chunk) = item {
                        buf.extend_from_slice(&chunk);
                    }
                }
                Ok((head.status, buf))
            }
            Err(e) => Err(e),
        }
    } else {
        match tokio::time::timeout(
            timeout,
            s.http.post(url).headers(hdrs).json(&payload).send(),
        )
        .await
        {
            Ok(Ok(resp)) => {
                let st = resp.status().as_u16();
                let body = resp.bytes().await.map(|b| b.to_vec()).unwrap_or_default();
                Ok((st, body))
            }
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("request timed out".into()),
        }
    };

    let latency_ms = started.elapsed().as_millis() as u64;
    match result {
        Ok((status, bytes)) => {
            let ok = (200..300).contains(&status);
            let preview = if ok
                && let Ok(v) = serde_json::from_slice::<Value>(&bytes)
                && let Ok(resp) = proto::decode_response(cand.provider.protocol, v)
            {
                resp.content
                    .iter()
                    .filter_map(|p| match p {
                        Part::Text { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("")
            } else {
                String::from_utf8_lossy(&bytes).chars().take(300).collect()
            };
            Ok(Json(json!({
                "ok": ok,
                "status": status,
                "latency_ms": latency_ms,
                "provider": cand.provider.id,
                "account": cand.account.id,
                "upstream_model": cand.model,
                "preview": preview,
            })))
        }
        Err(err) => Ok(Json(json!({
            "ok": false,
            "status": 0,
            "latency_ms": latency_ms,
            "provider": cand.provider.id,
            "account": cand.account.id,
            "upstream_model": cand.model,
            "error": err,
        }))),
    }
}

pub async fn config(State(s): State<Arc<AppState>>) -> Json<Value> {
    Json(json!(s.engine.config().redacted()))
}

pub async fn reload(State(s): State<Arc<AppState>>) -> ApiResult<Value> {
    s.engine.reload()?;
    s.plugins.reload(&s.engine.config().plugins);
    Ok(Json(json!({"ok": true})))
}

pub async fn events(State(s): State<Arc<AppState>>) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let rx = s.events.subscribe();
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    let data = serde_json::to_string(&ev).unwrap_or_default();
                    return Some((Ok(SseEvent::default().event("request").data(data)), rx));
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => return None,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}
