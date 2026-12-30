use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::{Value, json};
use sparrow_core::{Config, Engine};

#[derive(Default)]
struct Hits {
    bad: AtomicUsize,
    good: AtomicUsize,
    trunc: AtomicUsize,
}

fn sse_body(frames: &[String]) -> String {
    frames.iter().map(|f| format!("data: {f}\n\n")).collect()
}

async fn mock_chat(State(h): State<Arc<Hits>>, Path(tag): Path<String>, body: String) -> Response {
    let req: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    match tag.as_str() {
        "bad" => {
            h.bad.fetch_add(1, Ordering::SeqCst);
            (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "30")], "{\"error\":{\"message\":\"rate limited\"}}").into_response()
        }
        "trunc" => {
            h.trunc.fetch_add(1, Ordering::SeqCst);
            let chunk = json!({"id":"c1","model":"m","choices":[{"index":0,"delta":{"content":"partial"},"finish_reason":null}]});
            ([("content-type", "text/event-stream")], sse_body(&[chunk.to_string()])).into_response()
        }
        _ => {
            h.good.fetch_add(1, Ordering::SeqCst);
            if req["stream"] == json!(true) {
                let c = |d: Value, f: Value| json!({"id":"c1","model":req["model"],"choices":[{"index":0,"delta":d,"finish_reason":f}]}).to_string();
                let frames = vec![
                    c(json!({"role":"assistant","content":"Hello"}), Value::Null),
                    c(json!({"content":" from upstream"}), Value::Null),
                    c(json!({}), json!("stop")),
                    "[DONE]".to_string(),
                ];
                ([("content-type", "text/event-stream")], sse_body(&frames)).into_response()
            } else {
                axum::Json(json!({
                    "id":"c1","object":"chat.completion","model":req["model"],
                    "choices":[{"index":0,"message":{"role":"assistant","content":"pong"},"finish_reason":"stop"}],
                    "usage":{"prompt_tokens":3,"completion_tokens":1}
                }))
                .into_response()
            }
        }
    }
}

async fn mock_anthropic(body: String) -> Response {
    let req: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    axum::Json(json!({
        "id":"msg_1","type":"message","role":"assistant","model":req["model"],
        "content":[{"type":"text","text":format!("anthropic got {} messages", req["messages"].as_array().map(Vec::len).unwrap_or(0))}],
        "stop_reason":"end_turn","usage":{"input_tokens":5,"output_tokens":2}
    }))
    .into_response()
}

async fn spawn(router: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = l.local_addr().expect("addr");
    tokio::spawn(async move { axum::serve(l, router).await.ok() });
    format!("http://{addr}")
}

async fn setup() -> (String, Arc<Hits>, Arc<Engine>) {
    let hits = Arc::new(Hits::default());
    let upstream = spawn(
        Router::new()
            .route("/{tag}/chat/completions", post(mock_chat))
            .route("/anth/messages", post(mock_anthropic))
            .with_state(hits.clone()),
    )
    .await;
    let cfg = Config::parse(&format!(
        r#"
[server]
admin_token = "admin"
api_keys = ["client-key"]

[[providers]]
id = "bad"
protocol = "openai_chat"
base_url = "{upstream}/bad"
models = ["m"]
  [[providers.accounts]]
  id = "k"
  api_key = "x"
[[providers]]
id = "good"
protocol = "openai_chat"
base_url = "{upstream}/good"
models = ["m"]
  [[providers.accounts]]
  id = "k"
  api_key = "x"
[[providers]]
id = "trunc"
protocol = "openai_chat"
base_url = "{upstream}/trunc"
models = ["m"]
  [[providers.accounts]]
  id = "k"
[[providers]]
id = "anth"
protocol = "anthropic"
base_url = "{upstream}/anth"
models = ["claude"]
  [[providers.accounts]]
  id = "k"

[[groups]]
id = "fo"
  [[groups.members]]
  provider = "bad"
  model = "m"
  [[groups.members]]
  provider = "good"
  model = "m"
[[groups]]
id = "nofo"
  [[groups.members]]
  provider = "trunc"
  model = "m"
  [[groups.members]]
  provider = "good"
  model = "m"
"#
    ))
    .expect("config");
    let engine = Arc::new(Engine::new(cfg, None));
    let state = sparrow_server::AppState::new(engine.clone()).expect("state");
    let gw = spawn(sparrow_server::router(state)).await;
    (gw, hits, engine)
}

#[tokio::test]
async fn failover_before_first_byte_and_translate_stream() {
    let (gw, hits, engine) = setup().await;
    let c = reqwest::Client::new();
    // Anthropic client -> group whose first member 429s -> second member (OpenAI chat) streams.
    let resp = c
        .post(format!("{gw}/v1/messages"))
        .header("x-api-key", "client-key")
        .json(&json!({"model":"group/fo","max_tokens":10,"stream":true,"messages":[{"role":"user","content":"hi"}]}))
        .send()
        .await
        .expect("send");
    assert_eq!(resp.status(), 200);
    let text = resp.text().await.expect("body");
    assert!(text.contains("event: message_start"), "{text}");
    assert!(text.contains("Hello") && text.contains(" from upstream"), "{text}");
    assert!(text.contains("event: message_stop"), "{text}");
    assert_eq!(hits.bad.load(Ordering::SeqCst), 1);
    assert_eq!(hits.good.load(Ordering::SeqCst), 1);
    let st = engine.pool.status("bad", "k", true);
    assert_eq!(st.status, "cooldown");
    assert!(st.cooldown_remaining_secs > 20, "retry-after honoured");

    // Next request: cooling account goes last, so `good` is tried first.
    let resp = c
        .post(format!("{gw}/v1/chat/completions"))
        .bearer_auth("client-key")
        .json(&json!({"model":"group/fo","messages":[{"role":"user","content":"ping"}]}))
        .send()
        .await
        .expect("send");
    let v: Value = resp.json().await.expect("json");
    assert_eq!(v["choices"][0]["message"]["content"], "pong");
    assert_eq!(hits.bad.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn no_silent_switch_after_first_byte() {
    let (gw, hits, _) = setup().await;
    let resp = reqwest::Client::new()
        .post(format!("{gw}/v1/chat/completions"))
        .bearer_auth("client-key")
        .json(&json!({"model":"group/nofo","stream":true,"messages":[{"role":"user","content":"hi"}]}))
        .send()
        .await
        .expect("send");
    let text = resp.text().await.expect("body");
    assert!(text.contains("partial"));
    assert_eq!(hits.trunc.load(Ordering::SeqCst), 1);
    assert_eq!(hits.good.load(Ordering::SeqCst), 0, "must not fail over once bytes were sent");
}

#[tokio::test]
async fn cross_protocol_non_stream_and_auth() {
    let (gw, _, _) = setup().await;
    let c = reqwest::Client::new();
    let unauth = c.post(format!("{gw}/v1/chat/completions")).json(&json!({"model":"claude","messages":[]})).send().await.expect("send");
    assert_eq!(unauth.status(), 401);

    // OpenAI Chat client -> Anthropic upstream
    let v: Value = c
        .post(format!("{gw}/v1/chat/completions"))
        .bearer_auth("client-key")
        .json(&json!({"model":"anth/claude","messages":[{"role":"system","content":"s"},{"role":"user","content":"hi"}]}))
        .send()
        .await
        .expect("send")
        .json()
        .await
        .expect("json");
    assert_eq!(v["object"], "chat.completion");
    assert_eq!(v["model"], "anth/claude");
    assert_eq!(v["choices"][0]["message"]["content"], "anthropic got 1 messages");
    assert_eq!(v["usage"]["prompt_tokens"], 5);

    // Gemini client -> OpenAI upstream
    let v: Value = c
        .post(format!("{gw}/v1beta/models/good/m:generateContent"))
        .header("x-goog-api-key", "client-key")
        .json(&json!({"contents":[{"role":"user","parts":[{"text":"hi"}]}]}))
        .send()
        .await
        .expect("send")
        .json()
        .await
        .expect("json");
    assert_eq!(v["candidates"][0]["content"]["parts"][0]["text"], "pong");

    let unknown = c.post(format!("{gw}/v1/messages")).bearer_auth("client-key").json(&json!({"model":"zzz","messages":[]})).send().await.expect("send");
    assert_eq!(unknown.status(), 404);
}

#[tokio::test]
async fn management_api() {
    let (gw, _, engine) = setup().await;
    let c = reqwest::Client::new();
    assert_eq!(c.get(format!("{gw}/api/v1/status")).send().await.expect("send").status(), 401);
    let providers: Value = c.get(format!("{gw}/api/v1/providers")).bearer_auth("admin").send().await.expect("send").json().await.expect("json");
    assert_eq!(providers[0]["accounts"][0]["api_key"], "****");

    let created = c
        .post(format!("{gw}/api/v1/groups"))
        .bearer_auth("admin")
        .json(&json!({"id":"new","strategy":"rotate","members":[{"provider":"good","model":"m"}]}))
        .send()
        .await
        .expect("send");
    assert_eq!(created.status(), 201);
    assert!(engine.config().group("new").is_some());

    let bad = c
        .post(format!("{gw}/api/v1/groups"))
        .bearer_auth("admin")
        .json(&json!({"id":"x","members":[{"provider":"nope","model":"m"}]}))
        .send()
        .await
        .expect("send");
    assert_eq!(bad.status(), 422);

    let conflict = c.delete(format!("{gw}/api/v1/providers/good")).bearer_auth("admin").send().await.expect("send");
    assert_eq!(conflict.status(), 409);

    let route: Value = c.get(format!("{gw}/api/v1/route/group/new")).bearer_auth("admin").send().await.expect("send").json().await.expect("json");
    assert_eq!(route[0]["provider"], "good");

    let models: Value = c.get(format!("{gw}/v1/models")).bearer_auth("client-key").send().await.expect("send").json().await.expect("json");
    assert!(models["data"].as_array().expect("arr").iter().any(|m| m["id"] == "group/new"));
}

#[tokio::test]
async fn middleware_hooks_and_custom_strategy_end_to_end() {
    let dir = std::env::temp_dir().join(format!("sparrow-srv-mw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let mw_path = dir.join("custom.middleware.js");
    std::fs::write(
        &mw_path,
        r#"
export function onRequest(body, ctx) {
  if (body.reject_me) {
    ctx.reject(403, "nope");
    return;
  }
  if (body.rewrite) {
    body.model = "good/m";
    return body;
  }
}
export function onEvent(ev) {
  if (ev.choices && ev.choices[0] && ev.choices[0].delta && ev.choices[0].delta.content === " from upstream") {
    ev.choices[0].delta.content = " from middleware";
    return ev;
  }
}
export const strategies = {
  pickGood(pool, seats) {
    // Always pick seat with key starting with "good/" first.
    const idx = seats.map((_, i) => i);
    idx.sort((a, b) => (seats[a].key.startsWith("good/") ? -1 : 1) - (seats[b].key.startsWith("good/") ? -1 : 1));
    return idx;
  }
};
"#,
    )
    .expect("write mw");

    let (gw, hits, _engine) = setup().await;
    let c = reqwest::Client::new();

    // Register plugin via Management API.
    let add = c
        .post(format!("{gw}/api/v1/plugins"))
        .bearer_auth("admin")
        .json(&json!({"id": "custom", "path": mw_path.display().to_string(), "enabled": true}))
        .send()
        .await
        .expect("add plugin");
    assert_eq!(add.status(), 201);

    let strats: Value = c.get(format!("{gw}/api/v1/strategies")).bearer_auth("admin").send().await.expect("strats").json().await.expect("json");
    assert_eq!(strats[0]["id"], "custom/pickGood");

    // 1. onRequest ctx.reject returns 403 in inbound protocol shape.
    let rej = c
        .post(format!("{gw}/v1/chat/completions"))
        .bearer_auth("client-key")
        .json(&json!({"model":"good/m","reject_me":true,"messages":[]}))
        .send()
        .await
        .expect("send");
    assert_eq!(rej.status(), 403);
    assert!(rej.text().await.expect("text").contains("nope"));

    // 2. onRequest rewrite + onEvent SSE mutation.
    let stream_resp = c
        .post(format!("{gw}/v1/chat/completions"))
        .bearer_auth("client-key")
        .json(&json!({"model":"missing-before-rewrite","rewrite":true,"stream":true,"messages":[{"role":"user","content":"hi"}]}))
        .send()
        .await
        .expect("send");
    assert_eq!(stream_resp.status(), 200);
    let body = stream_resp.text().await.expect("body");
    assert!(body.contains("from middleware"), "{body}");
    assert!(body.contains("data: [DONE]"), "{body}");

    // 3. Custom strategy routes directly to `good` instead of `bad` (so hits.bad stays 0).
    let grp = c
        .post(format!("{gw}/api/v1/groups"))
        .bearer_auth("admin")
        .json(&json!({
            "id": "jsroute",
            "strategy": "custom/pickGood",
            "members": [{"provider":"bad","model":"m"},{"provider":"good","model":"m"}]
        }))
        .send()
        .await
        .expect("grp");
    assert_eq!(grp.status(), 201);

    let routed = c
        .post(format!("{gw}/v1/chat/completions"))
        .bearer_auth("client-key")
        .json(&json!({"model":"group/jsroute","messages":[{"role":"user","content":"hi"}]}))
        .send()
        .await
        .expect("routed");
    assert_eq!(routed.status(), 200);
    assert_eq!(hits.bad.load(Ordering::SeqCst), 0, "custom strategy should route straight to good");

    // Clean up plugin + temp dir.
    let del = c.delete(format!("{gw}/api/v1/plugins/custom")).bearer_auth("admin").send().await.expect("del");
    assert_eq!(del.status(), 200);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn m3_web_ui_sidecar_test_wiring_and_uds() {
    let (gw, _, engine) = setup().await;
    let c = reqwest::Client::new();

    // Embedded Web UI fallback serves HTML on `/`, 404 on unknown `/api/*`.
    let root = c.get(format!("{gw}/")).send().await.expect("root");
    assert_eq!(root.status(), 200);
    assert!(root.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").contains("text/html"));
    let miss_api = c.get(format!("{gw}/api/v1/does-not-exist")).bearer_auth("admin").send().await.expect("miss");
    assert_eq!(miss_api.status(), 404);

    // Sidecar status must NOT spawn Bun.
    let sc: Value = c.get(format!("{gw}/api/v1/sidecar")).bearer_auth("admin").send().await.expect("sc").json().await.expect("json");
    assert_eq!(sc["running"], json!(false));

    // Connectivity tester probes mock upstream.
    let test_res: Value = c
        .post(format!("{gw}/api/v1/test"))
        .bearer_auth("admin")
        .json(&json!({"model": "good/m", "prompt": "hi"}))
        .send()
        .await
        .expect("test")
        .json()
        .await
        .expect("json");
    assert_eq!(test_res["ok"], json!(true), "{test_res}");
    assert_eq!(test_res["preview"], json!("pong"));

    // Wiring endpoint lists all 5 built-in agents (claude, codex, opencode, dsh, ds-bot).
    let wiring: Value = c.get(format!("{gw}/api/v1/wiring")).bearer_auth("admin").send().await.expect("wiring").json().await.expect("json");
    assert_eq!(wiring.as_array().map(Vec::len), Some(5));

    // UDS listener serves /healthz and /api/v1/status.
    #[cfg(unix)]
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let sock = std::env::temp_dir().join(format!("sparrow-test-{}.sock", std::process::id()));
        let state = sparrow_server::AppState::new(engine).expect("state");
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let sock_clone = sock.clone();
        let srv = tokio::spawn(async move {
            let _ = sparrow_server::serve_uds(state, &sock_clone, async move {
                let _ = stop_rx.await;
            })
            .await;
        });
        for _ in 0..30 {
            if sock.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let mut stream = tokio::net::UnixStream::connect(&sock).await.expect("connect uds");
        stream.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await.expect("write");
        let mut resp = String::new();
        stream.read_to_string(&mut resp).await.expect("read");
        assert!(resp.contains("200 OK") && resp.ends_with("ok"), "{resp}");
        let _ = stop_tx.send(());
        let _ = srv.await;
        assert!(!sock.exists(), "uds socket must be removed on shutdown");
    }
}
