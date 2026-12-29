//! LLM gateway endpoints with protocol translation, middleware hooks, and
//! pre-first-byte failover.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::{Body, Bytes};
use axum::extract::{OriginalUri, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::{Stream, StreamExt};
use serde_json::{Value, json};
use sparrow_core::{Candidate, CoreError};
use sparrow_plugin_runtime::{AccountHookInfo, EventAction, MiddlewareSession, ProviderHookInfo, RequestInfo, SidecarFetchRequest, UsageRow};
use sparrow_protocol::{self as proto, CanonicalRequest, Protocol, SseParser, StreamEvent};
use tokio::sync::mpsc;

use crate::upstream;
use crate::{AppState, Event};

fn error_response(p: Protocol, status: StatusCode, msg: &str) -> Response {
    (status, axum::Json(proto::error_body(p, status.as_u16(), msg))).into_response()
}

fn protocol_name(p: Protocol) -> &'static str {
    match p {
        Protocol::OpenaiChat => "chat",
        Protocol::OpenaiResponses => "responses",
        Protocol::Anthropic => "anthropic",
        Protocol::Gemini => "gemini",
    }
}

fn origin_of(url_str: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url_str).ok()?;
    let host = parsed.host_str()?;
    let mut out = format!("{}://{host}", parsed.scheme());
    if let Some(port) = parsed.port() {
        out.push_str(&format!(":{port}"));
    }
    Some(out)
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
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

fn detect_agent(headers: &HeaderMap) -> Option<String> {
    let ua = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok())?.to_ascii_lowercase();
    if ua.contains("claude-cli") || ua.contains("claude-code") {
        Some("claude".into())
    } else if ua.contains("codex") {
        Some("codex".into())
    } else if ua.contains("opencode") {
        Some("opencode".into())
    } else {
        None
    }
}

type Q = Query<std::collections::HashMap<String, String>>;

pub async fn chat(State(s): State<Arc<AppState>>, uri: OriginalUri, Query(q): Q, h: HeaderMap, body: Bytes) -> Response {
    handle(s, Protocol::OpenaiChat, uri.path().to_string(), None, None, &q, h, body).await
}

pub async fn responses(State(s): State<Arc<AppState>>, uri: OriginalUri, Query(q): Q, h: HeaderMap, body: Bytes) -> Response {
    handle(s, Protocol::OpenaiResponses, uri.path().to_string(), None, None, &q, h, body).await
}

pub async fn messages(State(s): State<Arc<AppState>>, uri: OriginalUri, Query(q): Q, h: HeaderMap, body: Bytes) -> Response {
    handle(s, Protocol::Anthropic, uri.path().to_string(), None, None, &q, h, body).await
}

pub async fn gemini(
    State(s): State<Arc<AppState>>,
    uri: OriginalUri,
    Path(model_action): Path<String>,
    Query(q): Q,
    h: HeaderMap,
    body: Bytes,
) -> Response {
    let Some((model, action)) = model_action.rsplit_once(':') else {
        return error_response(Protocol::Gemini, StatusCode::NOT_FOUND, "expected models/{model}:{action}");
    };
    let stream = match action {
        "generateContent" => false,
        "streamGenerateContent" => true,
        _ => return error_response(Protocol::Gemini, StatusCode::NOT_FOUND, "unsupported action"),
    };
    handle(s, Protocol::Gemini, uri.path().to_string(), Some(model.to_string()), Some(stream), &q, h, body).await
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
    path: String,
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
    let init_val: Value = match serde_json::from_slice(&body) {
        Ok(v @ Value::Object(_)) => v,
        _ => return error_response(inbound, StatusCode::BAD_REQUEST, "request body must be a JSON object"),
    };
    let init_model = path_model.clone().or_else(|| init_val.get("model").and_then(Value::as_str).map(str::to_string)).unwrap_or_default();
    let init_stream = path_stream.unwrap_or_else(|| init_val.get("stream").and_then(Value::as_bool).unwrap_or(false));
    let agent_name = detect_agent(&headers);

    let mut mw = s.plugins.begin_request(RequestInfo {
        protocol: protocol_name(inbound).into(),
        model: init_model.clone(),
        stream: init_stream,
        path,
        agent: agent_name.clone(),
    });

    let (post_mw_bytes, raw) = if let Some(sess) = mw.as_mut() {
        match sess.on_request(body.to_vec()).await {
            Ok(modified) => match serde_json::from_slice::<Value>(&modified) {
                Ok(v @ Value::Object(_)) => (modified, v),
                _ => (body.to_vec(), init_val),
            },
            Err(reject) => {
                let code = StatusCode::from_u16(reject.status).unwrap_or(StatusCode::FORBIDDEN);
                s.plugins.record_usage(&UsageRow {
                    time: now_ms(),
                    agent: agent_name.unwrap_or_default(),
                    provider: String::new(),
                    provider_account: None,
                    model: init_model,
                    ms: 0,
                    status: code.as_u16(),
                    rejected: true,
                    tries: 0,
                });
                return error_response(inbound, code, &reject.message);
            }
        }
    } else {
        (body.to_vec(), init_val)
    };

    let model = path_model.or_else(|| raw.get("model").and_then(Value::as_str).map(str::to_string)).unwrap_or_default();
    let stream = path_stream.unwrap_or_else(|| raw.get("stream").and_then(Value::as_bool).unwrap_or(false));
    let candidates = match s.engine.plan_with(&model, Some(s.plugins.as_ref())) {
        Ok(c) => c,
        Err(e @ CoreError::UnknownModel(_)) => return error_response(inbound, StatusCode::NOT_FOUND, &e.to_string()),
        Err(e) => return error_response(inbound, StatusCode::SERVICE_UNAVAILABLE, &e.to_string()),
    };

    let mut ir_base: Option<CanonicalRequest> = None;
    let first_byte = Duration::from_secs(cfg.server.first_byte_timeout_secs.max(1));
    let mut last: Option<(u16, String)> = None;
    let mut tried: Vec<String> = Vec::new();
    let mut tries = 0u32;

    for cand in candidates {
        let label = format!("{}/{}@{}", cand.provider.id, cand.model, cand.account.id);
        if let Some(sess) = mw.as_mut() {
            let acct_info = AccountHookInfo {
                provider: cand.provider.id.clone(),
                account_id: cand.account.id.clone(),
                name: cand.account.id.clone(),
                kind: "key".into(),
                model: cand.model.clone(),
            };
            if let Some(by) = sess.on_account(&acct_info).await {
                tracing::info!(candidate = %label, plugin = %by, "passed over by middleware");
                tried.push(format!("{label} (skipped by {by})"));
                continue;
            }
        }

        let target = cand.provider.protocol;
        let (try_bytes, try_val, per_try_changed) = if let Some(sess) = mw.as_mut() {
            let pinfo = ProviderHookInfo {
                id: cand.provider.id.clone(),
                name: cand.provider.id.clone(),
                model: cand.model.clone(),
                origin: origin_of(&cand.provider.base_url),
            };
            let out = sess.on_provider(post_mw_bytes.clone(), &pinfo).await;
            let changed = out != post_mw_bytes;
            let parsed = serde_json::from_slice::<Value>(&out).ok().filter(Value::is_object).unwrap_or_else(|| raw.clone());
            (out, parsed, changed)
        } else {
            (post_mw_bytes.clone(), raw.clone(), false)
        };
        let _ = try_bytes;

        let upstream_body = if target == inbound {
            let mut b = try_val;
            if target != Protocol::Gemini {
                b["model"] = json!(cand.model);
            }
            b
        } else if per_try_changed {
            match proto::decode_request(inbound, try_val) {
                Ok(mut r) => {
                    r.model = cand.model.clone();
                    r.stream = stream;
                    proto::encode_request(target, &r)
                }
                Err(e) => return error_response(inbound, StatusCode::BAD_REQUEST, &e.to_string()),
            }
        } else {
            if ir_base.is_none() {
                match proto::decode_request(inbound, raw.clone()) {
                    Ok(r) => ir_base = Some(r),
                    Err(e) => return error_response(inbound, StatusCode::BAD_REQUEST, &e.to_string()),
                }
            }
            let Some(base) = ir_base.as_ref() else { continue };
            let mut r = base.clone();
            r.model = cand.model.clone();
            r.stream = stream;
            proto::encode_request(target, &r)
        };

        tries += 1;
        let started = Instant::now();
        let outcome = attempt(&s, &cand, inbound, &model, stream, &headers, upstream_body, first_byte, &mut mw).await;
        let ms = started.elapsed().as_millis() as u64;
        match outcome {
            Attempt::Done(resp) => {
                let st_code = resp.status().as_u16();
                s.emit(Event::request(&model, &cand, st_code, ms, &tried));
                s.plugins.record_usage(&UsageRow {
                    time: now_ms(),
                    agent: agent_name.unwrap_or_default(),
                    provider: cand.provider.id.clone(),
                    provider_account: Some(cand.account.id.clone()),
                    model: cand.model.clone(),
                    ms,
                    status: st_code,
                    rejected: false,
                    tries,
                });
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
    let (status, msg) = last.unwrap_or((404, "no usable candidates".into()));
    let code = if status == 429 {
        StatusCode::TOO_MANY_REQUESTS
    } else if status == 404 {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::BAD_GATEWAY
    };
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
    mw: &mut Option<MiddlewareSession>,
) -> Attempt {
    let key = cand.key();
    let guard = s.engine.pool.begin(&key);
    let cooldown = Duration::from_secs(cand.provider.cooldown_secs);
    let fail = |status: u16, msg: String, retry: Option<Duration>| {
        s.engine.pool.failure(&key, cooldown, retry, &msg);
        Attempt::Failover { status, message: msg }
    };
type ByteStream = Pin<Box<dyn Stream<Item = Result<Bytes, String>> + Send>>;

    let url = upstream::url_for(cand, stream);
    let hdrs = upstream::headers_for(cand, inbound, client_headers);
    let (status, retry_after, mut upstream_stream): (u16, Option<Duration>, ByteStream) =
        if let Some(ref plugin_prov) = cand.provider.plugin {
            let mut hmap = HashMap::new();
            for (k, v) in &hdrs {
                if let Ok(vs) = v.to_str() {
                    hmap.insert(k.to_string(), vs.to_string());
                }
            }
            let (head, rx) = match s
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
                        body: Some(body),
                    },
                    first_byte,
                )
                .await
            {
                Ok(pair) => pair,
                Err(e) => return fail(502, format!("sidecar: {e}"), None),
            };
            let retry = head.headers.get("retry-after").and_then(|v| v.parse::<u64>().ok()).map(Duration::from_secs);
            let st = futures_util::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|item| (item.map(Bytes::from), rx))
            });
            (head.status, retry, Box::pin(st))
        } else {
            let req = s
                .http
                .post(url)
                .headers(hdrs)
                .body(serde_json::to_vec(&body).unwrap_or_default());
            let resp = match tokio::time::timeout(first_byte, req.send()).await {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => return fail(502, format!("connect: {e}"), None),
                Err(_) => return fail(504, "timeout waiting for upstream headers".into(), None),
            };
            let st_code = resp.status().as_u16();
            let retry = upstream::retry_after(resp.headers());
            let st = resp.bytes_stream().map(|r| r.map_err(|e| e.to_string()));
            (st_code, retry, Box::pin(st))
        };

    if !(200..300).contains(&status) {
        let mut buf = Vec::new();
        while let Some(Ok(chunk)) = upstream_stream.next().await {
            buf.extend_from_slice(&chunk);
            if buf.len() > 64 * 1024 {
                break;
            }
        }
        let text = String::from_utf8_lossy(&buf).into_owned();
        if upstream::should_failover(status, &text) {
            return fail(status, format!("HTTP {status}: {}", text.chars().take(500).collect::<String>()), retry_after);
        }
        // Client error: return as-is (translated into the inbound error shape if needed).
        let code = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
        if cand.provider.protocol == inbound {
            return Attempt::Done((code, [(header::CONTENT_TYPE, "application/json")], text).into_response());
        }
        return Attempt::Done(error_response(inbound, code, &text));
    }

    if !stream {
        let mut buf = Vec::new();
        let read_res = tokio::time::timeout(first_byte, async {
            while let Some(item) = upstream_stream.next().await {
                let chunk = item?;
                buf.extend_from_slice(&chunk);
            }
            Ok::<_, String>(())
        })
        .await;
        match read_res {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return fail(502, format!("read body: {e}"), None),
            Err(_) => return fail(504, "timeout reading upstream body".into(), None),
        }
        let bytes = buf;
        s.engine.pool.success(&key);
        drop(guard);
        let mut out_bytes = if cand.provider.protocol == inbound {
            bytes
        } else {
            let v: Value = match serde_json::from_slice(&bytes) {
                Ok(v) => v,
                Err(e) => return Attempt::Done(error_response(inbound, StatusCode::BAD_GATEWAY, &format!("invalid upstream JSON: {e}"))),
            };
            match proto::decode_response(cand.provider.protocol, v) {
                Ok(mut r) => {
                    r.model = client_model.to_string();
                    serde_json::to_vec(&proto::encode_response(inbound, &r)).unwrap_or_default()
                }
                Err(e) => return Attempt::Done(error_response(inbound, StatusCode::BAD_GATEWAY, &e.to_string())),
            }
        };
        if let Some(sess) = mw.as_mut()
            && sess.has_response_hooks()
        {
            out_bytes = sess.on_response(out_bytes, status).await;
        }
        return Attempt::Done(([(header::CONTENT_TYPE, "application/json")], out_bytes).into_response());
    }

    // Streaming: wait for the first body chunk before committing to this candidate.
    let first = match tokio::time::timeout(first_byte, upstream_stream.next()).await {
        Ok(Some(Ok(b))) => b,
        Ok(Some(Err(e))) => return fail(502, format!("stream error before first byte: {e}"), None),
        Ok(None) => return fail(502, "upstream closed stream before first byte".into(), None),
        Err(_) => return fail(504, "timeout waiting for first byte".into(), None),
    };
    s.engine.pool.success(&key);
    // Committed: move middleware session into the stream task if it has `onEvent`.
    let event_mw = if mw.as_ref().is_some_and(MiddlewareSession::has_event_hooks) { mw.take() } else { None };
    let (tx, rx) = mpsc::channel::<Bytes>(64);
    let target = cand.provider.protocol;
    let model = client_model.to_string();
    tokio::spawn(async move {
        let _guard = guard;
        let mut event_mw = event_mw;
        if target == inbound {
            if let Some(sess) = event_mw.as_mut() {
                let mut sse = SseEventFilter::new();
                if send_filtered_bytes(&tx, sess, sse.feed(&first)).await.is_err() {
                    return;
                }
                while let Some(chunk) = upstream_stream.next().await {
                    match chunk {
                        Ok(b) => {
                            if send_filtered_bytes(&tx, sess, sse.feed(&b)).await.is_err() {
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
                let _ = send_filtered_bytes(&tx, sess, sse.finish()).await;
                return;
            }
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
                        if send_frame(&tx, event_mw.as_mut(), &f).await.is_err() {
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
                if send_frame(&tx, event_mw.as_mut(), &f).await.is_err() {
                    return;
                }
            }
        }
        for f in enc.finish() {
            if send_frame(&tx, event_mw.as_mut(), &f).await.is_err() {
                return;
            }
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

async fn send_frame(tx: &mpsc::Sender<Bytes>, mw: Option<&mut MiddlewareSession>, f: &proto::SseFrame) -> Result<(), ()> {
    if let Some(sess) = mw
        && f.data.trim_start().starts_with('{')
    {
        let ev_name = f.event.as_deref().unwrap_or("");
        match sess.on_event(ev_name, f.data.as_bytes().to_vec()).await {
            EventAction::Drop => return Ok(()),
            EventAction::Replace(new_data) => {
                let mut out = String::new();
                if let Some(name) = &f.event {
                    out.push_str(&format!("event: {name}\n"));
                }
                out.push_str("data: ");
                out.push_str(&String::from_utf8_lossy(&new_data));
                out.push_str("\n\n");
                return tx.send(Bytes::from(out)).await.map_err(|_| ());
            }
            EventAction::Keep => {}
        }
    }
    tx.send(f.to_bytes()).await.map_err(|_| ())
}

enum SsePiece {
    Raw(Vec<u8>),
    JsonEvent { name: String, data: Vec<u8>, prefix: Vec<u8>, suffix: Vec<u8> },
}

/// Splits raw SSE bytes into complete events and comment lines so `: keepalive`
/// comments pass through immediately without buffering.
struct SseEventFilter {
    buf: Vec<u8>,
}

impl SseEventFilter {
    fn new() -> Self {
        Self { buf: Vec::new() }
    }

    fn feed(&mut self, chunk: &[u8]) -> Vec<SsePiece> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        loop {
            // Flush leading comment/blank lines immediately.
            let mut comment_end = 0usize;
            while comment_end < self.buf.len() {
                if self.buf[comment_end] == b'\n' {
                    comment_end += 1;
                } else if self.buf[comment_end] == b'\r' && comment_end + 1 < self.buf.len() && self.buf[comment_end + 1] == b'\n' {
                    comment_end += 2;
                } else if self.buf[comment_end] == b':' {
                    if let Some(nl) = self.buf[comment_end..].iter().position(|&b| b == b'\n') {
                        comment_end += nl + 1;
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
            if comment_end > 0 {
                out.push(SsePiece::Raw(self.buf.drain(..comment_end).collect()));
                continue;
            }
            let Some((end_idx, sep_len)) = find_event_end(&self.buf) else {
                break;
            };
            let ev: Vec<u8> = self.buf.drain(..end_idx + sep_len).collect();
            out.push(parse_sse_piece(ev));
        }
        out
    }

    fn finish(mut self) -> Vec<SsePiece> {
        if self.buf.is_empty() {
            Vec::new()
        } else {
            let tail = std::mem::take(&mut self.buf);
            vec![SsePiece::Raw(tail)]
        }
    }
}

fn find_event_end(b: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0usize;
    while i < b.len() {
        let rel = b[i..].iter().position(|&c| c == b'\n')?;
        let nl = i + rel;
        let rest = &b[nl + 1..];
        if rest.first() == Some(&b'\n') {
            return Some((nl, 2));
        }
        if nl > 0 && b[nl - 1] == b'\r' && rest.len() >= 2 && rest[0] == b'\r' && rest[1] == b'\n' {
            return Some((nl - 1, 4));
        }
        i = nl + 1;
    }
    None
}

fn parse_sse_piece(ev: Vec<u8>) -> SsePiece {
    let mut name = String::new();
    let mut data_span: Option<(usize, usize, usize)> = None; // (line_start, val_start, line_end_no_eol)
    let mut off = 0usize;
    while off < ev.len() {
        let line_len = ev[off..].iter().position(|&b| b == b'\n').map(|p| p + 1).unwrap_or(ev.len() - off);
        let line = &ev[off..off + line_len];
        let trimmed = match line.strip_suffix(b"\r\n").or_else(|| line.strip_suffix(b"\n")) {
            Some(t) => t,
            None => line,
        };
        if let Some(rest) = trimmed.strip_prefix(b"event:") {
            name = String::from_utf8_lossy(rest).trim().to_string();
        } else if trimmed.starts_with(b"data:") {
            if data_span.is_some() {
                return SsePiece::Raw(ev);
            }
            let val_off = if trimmed.get(5) == Some(&b' ') { 6 } else { 5 };
            data_span = Some((off, off + val_off, off + trimmed.len()));
        }
        off += line_len;
    }
    let Some((_, val_start, val_end)) = data_span else {
        return SsePiece::Raw(ev);
    };
    let data = &ev[val_start..val_end];
    if data.first() != Some(&b'{') {
        return SsePiece::Raw(ev);
    }
    SsePiece::JsonEvent {
        name,
        data: data.to_vec(),
        prefix: ev[..val_start].to_vec(),
        suffix: ev[val_end..].to_vec(),
    }
}

async fn send_filtered_bytes(tx: &mpsc::Sender<Bytes>, sess: &mut MiddlewareSession, pieces: Vec<SsePiece>) -> Result<(), ()> {
    for piece in pieces {
        match piece {
            SsePiece::Raw(b) => tx.send(Bytes::from(b)).await.map_err(|_| ())?,
            SsePiece::JsonEvent { name, data, prefix, suffix } => match sess.on_event(&name, data.clone()).await {
                EventAction::Drop => {}
                EventAction::Replace(new_data) => {
                    let mut out = Vec::with_capacity(prefix.len() + new_data.len() + suffix.len());
                    out.extend_from_slice(&prefix);
                    out.extend_from_slice(&new_data);
                    out.extend_from_slice(&suffix);
                    tx.send(Bytes::from(out)).await.map_err(|_| ())?;
                }
                EventAction::Keep => {
                    let mut out = Vec::with_capacity(prefix.len() + data.len() + suffix.len());
                    out.extend_from_slice(&prefix);
                    out.extend_from_slice(&data);
                    out.extend_from_slice(&suffix);
                    tx.send(Bytes::from(out)).await.map_err(|_| ())?;
                }
            },
        }
    }
    Ok(())
}
