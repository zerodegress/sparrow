//! Management API (`/api/v1/*`), shared by CLI, Web UI and GPUI.

use std::convert::Infallible;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::Stream;
use serde_json::{Value, json};
use sparrow_core::config::is_masked;
use sparrow_core::{CoreError, GroupConfig, PluginConfig, ProviderConfig, Router};

use crate::AppState;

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
        "config_path": s.engine.path().map(|p| p.display().to_string()),
        "providers": cfg.providers.len(),
        "groups": cfg.groups.len(),
        "plugins": cfg.plugins.len(),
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
        // Masked keys coming back from the UI mean "unchanged".
        for a in &mut p.accounts {
            if is_masked(&a.api_key)
                && let Some(old) = slot.accounts.iter().find(|o| o.id == a.id) {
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
