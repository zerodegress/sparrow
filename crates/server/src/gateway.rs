//! LLM gateway endpoints with protocol translation and pre-first-byte failover.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use serde_json::{Value, json};
use sparrow_core::{Candidate, CoreError};
use sparrow_protocol::{self as proto, CanonicalRequest, Protocol, SseParser, StreamEvent};
use tokio::sync::mpsc;

use crate::upstream;
use crate::{AppState, Event};

fn error_response(p: Protocol, status: StatusCode, msg: &str) -> Response {
    (status, axum::Json(proto::error_body(p, status.as_u16(), msg))).into_response()
}

fn client_key(headers: &HeaderMap, query: &std::collections::HashMap<String, String>) -> Option<String> {
    if let Some(v) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        return Some(v.strip_prefix("Bearer ").unwrap_or(v).trim().to_string());
    }
    for h in ["x-api-key", "x-goog-api-key"] {
        if let Some(v) = headers.get(h).and_then(|v| v.to_str().ok()) {
            return Some(v.trim().to_string());
        }
    }
    query.get("key").cloned()
}

type Q = Query<std::collections::HashMap<String, String>>;

pub async fn chat(State(s): State<Arc<AppState>>, Query(q): Q, h: HeaderMap, body: Bytes) -> Response {
    handle(s, Protocol::OpenaiChat, None, None, &q, h, body).await
}

pub async fn responses(State(s): State<Arc<AppState>>, Query(q): Q, h: HeaderMap, body: Bytes) -> Response {
    handle(s, Protocol::OpenaiResponses, None, None, &q, h, body).await
}

pub async fn messages(State(s): State<Arc<AppState>>, Query(q): Q, h: HeaderMap, body: Bytes) -> Response {
    handle(s, Protocol::Anthropic, None, None, &q, h, body).await
}

pub async fn gemini(State(s): State<Arc<AppState>>, Path(model_action): Path<String>, Query(q): Q, h: HeaderMap, body: Bytes) -> Response {
    let Some((model, action)) = model_action.rsplit_once(':') else {
        return error_response(Protocol::Gemini, StatusCode::NOT_FOUND, "expected models/{model}:{action}");
    };
    let stream = match action {
        "generateContent" => false,
        "streamGenerateContent" => true,
        _ => return error_response(Protocol::Gemini, StatusCode::NOT_FOUND, "unsupported action"),
    };
    handle(s, Protocol::Gemini, Some(model.to_string()), Some(stream), &q, h, body).await
}

pub async fn list_models(State(s): State<Arc<AppState>>, Query(q): Q, h: HeaderMap) -> Response {
    let cfg = s.engine.config();
    if !authorized(&cfg.server.api_keys, &h, &q) {
        return error_response(Protocol::OpenaiChat, StatusCode::UNAUTHORIZED, "invalid api key");
    }
    let data: Vec<Value> = sparrow_core::Router::models(&cfg)
        .into_iter()
        .map(|id| json!({"id": id, "object": "model", "created": 0, "owned_by": "sparrow"}))
        .collect();
    axum::Json(json!({"object":"list","data":data})).into_response()
}

fn authorized(keys: &[String], h: &HeaderMap, q: &std::collections::HashMap<String, String>) -> bool {
    keys.is_empty() || client_key(h, q).is_some_and(|k| keys.contains(&k))
}

/// Outcome of trying one candidate.
enum Attempt {
    Done(Response),
    Failover { status: u16, message: String },
}

#[allow(clippy::too_many_arguments)]
async fn handle(
    s: Arc<AppState>,
    inbound: Protocol,
    path_model: Option<String>,
    path_stream: Option<bool>,
    q: &std::collections::HashMap<String, String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let cfg = s.engine.config();
    if !authorized(&cfg.server.api_keys, &headers, q) {
        return error_response(inbound, StatusCode::UNAUTHORIZED, "invalid api key");
    }
    let raw: Value = match serde_json::from_slice(&body) {
        Ok(v @ Value::Object(_)) => v,
        _ => return error_response(inbound, StatusCode::BAD_REQUEST, "request body must be a JSON object"),
    };
    let model = path_model.or_else(|| raw.get("model").and_then(Value::as_str).map(str::to_string)).unwrap_or_default();
    let stream = path_stream.unwrap_or_else(|| raw.get("stream").and_then(Value::as_bool).unwrap_or(false));
    let candidates = match s.engine.plan(&model) {
        Ok(c) => c,
        Err(e @ CoreError::UnknownModel(_)) => return error_response(inbound, StatusCode::NOT_FOUND, &e.to_string()),
        Err(e) => return error_response(inbound, StatusCode::SERVICE_UNAVAILABLE, &e.to_string()),
    };
    let mut ir: Option<CanonicalRequest> = None;
    let first_byte = Duration::from_secs(cfg.server.first_byte_timeout_secs.max(1));
    let mut last: Option<(u16, String)> = None;
    let mut tried: Vec<String> = Vec::new();
    for cand in candidates {
        let target = cand.provider.protocol;
        let upstream_body = if target == inbound {
            let mut b = raw.clone();
            if target != Protocol::Gemini {
                b["model"] = json!(cand.model);
            }
            b
        } else {
            if ir.is_none() {
                match proto::decode_request(inbound, raw.clone()) {
                    Ok(r) => ir = Some(r),
                    Err(e) => return error_response(inbound, StatusCode::BAD_REQUEST, &e.to_string()),
                }
            }
            let Some(base) = ir.as_ref() else { continue };
            let mut r = base.clone();
            r.model = cand.model.clone();
            r.stream = stream;
            proto::encode_request(target, &r)
        };
        let started = Instant::now();
        let label = format!("{}/{}@{}", cand.provider.id, cand.model, cand.account.id);
        let outcome = attempt(&s, &cand, inbound, &model, stream, &headers, upstream_body, first_byte).await;
        let ms = started.elapsed().as_millis() as u64;
        match outcome {
            Attempt::Done(resp) => {
                s.emit(Event::request(&model, &cand, resp.status().as_u16(), ms, &tried));
                return resp;
            }
            Attempt::Failover { status, message } => {
                tracing::warn!(candidate = %label, status, %message, "upstream failed, trying next candidate");
                s.emit(Event::request(&model, &cand, status, ms, &tried));
                tried.push(label);
                last = Some((status, message));
            }
        }
    }
    let (status, msg) = last.unwrap_or((503, "no candidates".into()));
    let code = if status == 429 { StatusCode::TOO_MANY_REQUESTS } else { StatusCode::BAD_GATEWAY };
    error_response(inbound, code, &format!("all upstreams failed (tried {}): {msg}", tried.join(", ")))
}

#[allow(clippy::too_many_arguments)]
async fn attempt(
    s: &Arc<AppState>,
    cand: &Candidate,
    inbound: Protocol,
    client_model: &str,
    stream: bool,
    client_headers: &HeaderMap,
    body: Value,
    first_byte: Duration,
) -> Attempt {
    let key = cand.key();
    let guard = s.engine.pool.begin(&key);
    let cooldown = Duration::from_secs(cand.provider.cooldown_secs);
    let fail = |status: u16, msg: String, retry: Option<Duration>| {
        s.engine.pool.failure(&key, cooldown, retry, &msg);
        Attempt::Failover { status, message: msg }
    };
    let req = s
        .http
        .post(upstream::url_for(cand, stream))
        .headers(upstream::headers_for(cand, inbound, client_headers))
        .body(serde_json::to_vec(&body).unwrap_or_default());
    let resp = match tokio::time::timeout(first_byte, req.send()).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => return fail(502, format!("connect: {e}"), None),
        Err(_) => return fail(504, "timeout waiting for upstream headers".into(), None),
    };
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        let retry = upstream::retry_after(resp.headers());
        let text = resp.text().await.unwrap_or_default();
        if upstream::should_failover(status, &text) {
            return fail(status, format!("HTTP {status}: {}", text.chars().take(500).collect::<String>()), retry);
        }
        // Client error: return as-is (translated into the inbound error shape if needed).
        let code = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
        if cand.provider.protocol == inbound {
            return Attempt::Done((code, [(header::CONTENT_TYPE, "application/json")], text).into_response());
        }
        return Attempt::Done(error_response(inbound, code, &text));
    }

    if !stream {
        let bytes = match tokio::time::timeout(first_byte, resp.bytes()).await {
            Ok(Ok(b)) => b,
            Ok(Err(e)) => return fail(502, format!("read body: {e}"), None),
            Err(_) => return fail(504, "timeout reading upstream body".into(), None),
        };
        s.engine.pool.success(&key);
        drop(guard);
        if cand.provider.protocol == inbound {
            return Attempt::Done(([(header::CONTENT_TYPE, "application/json")], bytes).into_response());
        }
        let v: Value = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(e) => return Attempt::Done(error_response(inbound, StatusCode::BAD_GATEWAY, &format!("invalid upstream JSON: {e}"))),
        };
        return match proto::decode_response(cand.provider.protocol, v) {
            Ok(mut r) => {
                r.model = client_model.to_string();
                Attempt::Done(axum::Json(proto::encode_response(inbound, &r)).into_response())
            }
            Err(e) => Attempt::Done(error_response(inbound, StatusCode::BAD_GATEWAY, &e.to_string())),
        };
    }

    // Streaming: wait for the first body chunk before committing to this candidate.
    let mut upstream_stream = resp.bytes_stream();
    let first = match tokio::time::timeout(first_byte, upstream_stream.next()).await {
        Ok(Some(Ok(b))) => b,
        Ok(Some(Err(e))) => return fail(502, format!("stream error before first byte: {e}"), None),
        Ok(None) => return fail(502, "upstream closed stream before first byte".into(), None),
        Err(_) => return fail(504, "timeout waiting for first byte".into(), None),
    };
    s.engine.pool.success(&key);
    // From here on: committed. Errors are surfaced in-stream, never silently retried.
    let (tx, rx) = mpsc::channel::<Bytes>(64);
    let target = cand.provider.protocol;
    let model = client_model.to_string();
    tokio::spawn(async move {
        let _guard = guard;
        if target == inbound {
            if tx.send(first).await.is_err() {
                return;
            }
            while let Some(chunk) = upstream_stream.next().await {
                match chunk {
                    Ok(b) => {
                        if tx.send(b).await.is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        let mut enc = proto::stream_encoder(inbound, &model);
                        for f in enc.encode(&StreamEvent::Error { message: format!("upstream stream error: {e}") }) {
                            let _ = tx.send(f.to_bytes()).await;
                        }
                        return;
                    }
                }
            }
            return;
        }
        let mut parser = SseParser::new();
        let mut dec = proto::stream_decoder(target);
        let mut enc = proto::stream_encoder(inbound, &model);
        let mut pending = Some(first);
        loop {
            let chunk = match pending.take() {
                Some(b) => Some(Ok(b)),
                None => upstream_stream.next().await,
            };
            let (events, end) = match chunk {
                Some(Ok(b)) => (parser.feed(&b), false),
                Some(Err(e)) => {
                    for f in enc.encode(&StreamEvent::Error { message: format!("upstream stream error: {e}") }) {
                        let _ = tx.send(f.to_bytes()).await;
                    }
                    return;
                }
                None => (parser.finish(), true),
            };
            for ev in &events {
                let canon = match dec.feed(ev) {
                    Ok(c) => c,
                    Err(e) => {
                        tracing::debug!(error = %e, data = %ev.data, "skipping undecodable upstream event");
                        continue;
                    }
                };
                for ce in &canon {
                    for f in enc.encode(ce) {
                        if tx.send(f.to_bytes()).await.is_err() {
                            return;
                        }
                    }
                }
            }
            if end {
                break;
            }
        }
        for ce in dec.finish() {
            for f in enc.encode(&ce) {
                let _ = tx.send(f.to_bytes()).await;
            }
        }
        for f in enc.finish() {
            let _ = tx.send(f.to_bytes()).await;
        }
    });
    let body = Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|b| (Ok::<_, std::io::Error>(b), rx))
    }));
    Attempt::Done(
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream")
            .header(header::CACHE_CONTROL, "no-cache")
            .body(body)
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()),
    )
}

