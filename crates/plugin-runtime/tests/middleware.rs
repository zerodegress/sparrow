use std::time::Duration;

use serde_json::{Value, json};
use sparrow_core::PluginConfig;
use sparrow_core::router::{Seat, StrategyResolver};
use sparrow_plugin_runtime::{
    AccountHookInfo, EventAction, HookTimeouts, PluginManager, ProviderHookInfo, Reject, RequestInfo, UsageRow,
};
use tempfile::TempDir;

fn write_plugin(dir: &TempDir, name: &str, code: &str) -> PluginConfig {
    let path = dir.path().join(name);
    std::fs::write(&path, code).expect("write plugin");
    PluginConfig {
        id: name.split('.').next().unwrap_or("plug").to_string(),
        path: path.display().to_string(),
        kind: sparrow_core::PluginKind::Auto,
        enabled: true,
        options: serde_json::Map::new(),
    }
}

fn req_info(model: &str, stream: bool) -> RequestInfo {
    RequestInfo {
        protocol: "chat".into(),
        model: model.into(),
        stream,
        path: "/v1/chat/completions".into(),
        agent: Some("claude".into()),
    }
}

#[tokio::test]
async fn full_hook_chain_and_shared_state() {
    let dir = TempDir::new().expect("tempdir");
    let mut cfg = write_plugin(
        &dir,
        "chain.middleware.js",
        r#"
export const events = ["content_block_delta", "message"];
export default {
  onRequest(body, ctx) {
    ctx.state.tag = ctx.options.tag || "default";
    body.model = ctx.options.mapTo || body.model;
    body.metadata = { tag: ctx.state.tag };
    return body;
  },
  onProvider(body, ctx) {
    body.seen_provider = ctx.provider.id;
    body.seen_tag = ctx.state.tag;
    return body;
  },
  onEvent(ev, ctx) {
    if (ev.drop) return null;
    if (ev.keep) return undefined;
    ev.tag = ctx.state.tag;
    return ev;
  },
  onResponse(resp, ctx) {
    resp.http_status = ctx.status;
    resp.tag = ctx.state.tag;
    return resp;
  }
};
"#,
    );
    cfg.options.insert("tag".into(), json!("v1"));
    cfg.options.insert("mapTo".into(), json!("mapped-model"));

    let mgr = PluginManager::new(Some(dir.path().to_path_buf()));
    mgr.reload(&[cfg]);
    let mut sess = mgr.begin_request(req_info("orig-model", true)).expect("session");

    let req_out: Value = serde_json::from_slice(&sess.on_request(br#"{"model":"orig-model","id":9007199254740993}"#.to_vec()).await.expect("req"))
        .expect("json");
    // Preserve >53-bit integer across JS round-trip!
    assert_eq!(req_out["id"].as_u64(), Some(9007199254740993));

    // Per-try isolation on onProvider: provider B must not see provider A's rewrite.
    let base_bytes = serde_json::to_vec(&req_out).expect("vec");
    let prov_a: Value = serde_json::from_slice(
        &sess
            .on_provider(base_bytes.clone(), &ProviderHookInfo { id: "a".into(), name: "A".into(), model: "m".into(), origin: None })
            .await,
    )
    .expect("json");
    let prov_b: Value = serde_json::from_slice(
        &sess
            .on_provider(base_bytes, &ProviderHookInfo { id: "b".into(), name: "B".into(), model: "m".into(), origin: None })
            .await,
    )
    .expect("json");

    let ev_mod = match sess.on_event("message", br#"{"text":"hi"}"#.to_vec()).await {
        EventAction::Replace(b) => serde_json::from_slice::<Value>(&b).expect("json"),
        other => panic!("expected replace, got {other:?}"),
    };
    let ev_drop = sess.on_event("message", br#"{"drop":true}"#.to_vec()).await;
    let ev_keep = sess.on_event("message", br#"{"keep":true}"#.to_vec()).await;
    let ev_skip_filter = sess.on_event("ping", br#"{"ping":true}"#.to_vec()).await;
    let resp_out: Value = serde_json::from_slice(&sess.on_response(br#"{"ok":true}"#.to_vec(), 200).await).expect("json");

    assert_eq!(ev_drop, EventAction::Drop);
    assert_eq!(ev_keep, EventAction::Keep);
    assert_eq!(ev_skip_filter, EventAction::Keep);

    insta::assert_json_snapshot!(json!({
        "request": req_out,
        "provider_a": prov_a["seen_provider"],
        "provider_b": prov_b["seen_provider"],
        "event_modified": ev_mod,
        "response": resp_out,
    }));
}

#[tokio::test]
async fn reject_and_account_skip_work() {
    let dir = TempDir::new().expect("tempdir");
    let cfg = write_plugin(
        &dir,
        "guard.middleware.js",
        r#"
export function onRequest(body, ctx) {
  if (body.blocked) {
    ctx.reject(403, "blocked by policy");
    return;
  }
}
export function onAccount(account, ctx) {
  if (account.provider === "bad") return { skip: true };
  if (account.ref.includes("secret-acct")) throw new Error("leaked raw id");
}
"#,
    );
    let mgr = PluginManager::new(Some(dir.path().to_path_buf()));
    mgr.reload(&[cfg]);

    let mut s1 = mgr.begin_request(req_info("m", false)).expect("session");
    let err = s1.on_request(br#"{"blocked":true}"#.to_vec()).await.expect_err("should reject");
    assert_eq!(err, Reject { status: 403, message: "blocked by policy".into() });

    let mut s2 = mgr.begin_request(req_info("m", false)).expect("session");
    let skipped = s2
        .on_account(&AccountHookInfo { provider: "bad".into(), account_id: "secret-acct".into(), name: "bad".into(), kind: "key".into(), model: "m".into() })
        .await;
    assert_eq!(skipped.as_deref(), Some("guard"));
    let allowed = s2
        .on_account(&AccountHookInfo { provider: "good".into(), account_id: "secret-acct".into(), name: "good".into(), kind: "key".into(), model: "m".into() })
        .await;
    assert_eq!(allowed, None);
}

#[tokio::test]
async fn strategies_share_state_with_on_usage_and_fail_open() {
    let dir = TempDir::new().expect("tempdir");
    let cfg = write_plugin(
        &dir,
        "latency.gateway.js",
        r#"
const scores = {};
export function onUsage(row) {
  scores[row.provider] = row.ms;
}
export const strategies = {
  fastest(pool, seats) {
    const idx = seats.map((_, i) => i);
    idx.sort((a, b) => (scores[seats[a].key] ?? 9999) - (scores[seats[b].key] ?? 9999));
    return idx;
  },
  broken: {
    order() {
      return [0, 0]; // invalid permutation -> fail open
    }
  }
};
"#,
    );
    let mgr = PluginManager::new(Some(dir.path().to_path_buf()));
    mgr.reload(&[cfg]);
    assert_eq!(mgr.strategies().len(), 2);

    mgr.record_usage(&UsageRow {
        time: 1,
        agent: "cli".into(),
        provider: "slow".into(),
        provider_account: None,
        model: "m".into(),
        ms: 500,
        status: 200,
        rejected: false,
        tries: 1,
    });
    mgr.record_usage(&UsageRow {
        time: 2,
        agent: "cli".into(),
        provider: "fast".into(),
        provider_account: None,
        model: "m".into(),
        ms: 20,
        status: 200,
        rejected: false,
        tries: 1,
    });
    tokio::time::sleep(Duration::from_millis(80)).await;

    let seats = vec![
        Seat { key: "slow".into(), account: false, known: false, learns: false, used: 0.0, soon: vec![], pace: 0.0, weight: 1.0, resting: false, tokens: 0.0 },
        Seat { key: "fast".into(), account: false, known: false, learns: false, used: 0.0, soon: vec![], pace: 0.0, weight: 1.0, resting: false, tokens: 0.0 },
    ];
    let order = mgr.order("latency/fastest", "g:smart", &seats).expect("order");
    assert_eq!(order, vec![1, 0]);
    assert!(mgr.order("latency/broken", "g:smart", &seats).is_none());
}

#[tokio::test]
async fn timeout_interrupts_infinite_loop_and_fails_open() {
    let dir = TempDir::new().expect("tempdir");
    let cfg = write_plugin(
        &dir,
        "hang.middleware.js",
        r#"
export function onRequest(body) {
  while (true) {}
}
export function onResponse(resp) {
  resp.should_not_run = true;
  return resp;
}
"#,
    );
    let fast = HookTimeouts {
        request: Duration::from_millis(60),
        response: Duration::from_millis(60),
        event: Duration::from_millis(60),
        load: Duration::from_secs(2),
        strategy: Duration::from_millis(60),
        usage: Duration::from_millis(60),
    };
    let mgr = PluginManager::with_timeouts(Some(dir.path().to_path_buf()), fast);
    mgr.reload(&[cfg]);
    let mut sess = mgr.begin_request(req_info("m", false)).expect("session");
    let orig = br#"{"hello":"world"}"#.to_vec();
    let out = sess.on_request(orig.clone()).await.expect("fail open");
    assert_eq!(out, orig);
    // Because it timed out, it must sit out onResponse for the rest of this request.
    let resp_orig = br#"{"ok":true}"#.to_vec();
    let resp_out = sess.on_response(resp_orig.clone(), 200).await;
    assert_eq!(resp_out, resp_orig);
    assert!(mgr.statuses()[0].failures >= 1);
}

#[test]
fn agent_plugin_declarative_and_hook_roundtrip() {
    use sparrow_wiring::{ConnectOptions, WireState, WiringManager};

    let dir = TempDir::new().expect("tempdir");
    let json_cfg = dir.path().join("mytool.json");
    let text_cfg = dir.path().join("mytool.yml");
    std::fs::write(&json_cfg, "{\n  \"keep\": 1\n}\n").expect("write json");
    std::fs::write(&text_cfg, "theme: dark\n").expect("write yml");

    let script = format!(
        r##"
export const agents = [
  {{
    id: "my-json-tool",
    name: "My JSON Tool",
    description: "Custom declarative JSON agent",
    color: "#0ea5e9",
    glyph: "JT",
    configPath: {json_path},
    format: "json",
    fields: {{
      baseUrl: "endpoint.url",
      apiKey: "endpoint.key",
      model: "defaultModel"
    }}
  }},
  {{
    id: "my-yaml-tool",
    name: "My YAML Tool",
    configPath: {text_path},
    format: "text",
    connect(current, opts) {{
      const marker = "sparrow_url: " + opts.baseUrl;
      return {{ content: current + marker + "\n", expectedText: marker }};
    }},
    disconnect(current, previous) {{
      return previous ?? current;
    }},
    check(current, state) {{
      return current.includes(state.expectedText) ? [] : ["sparrow_url missing"];
    }}
  }}
];
"##,
        json_path = serde_json::to_string(&json_cfg.display().to_string()).expect("json"),
        text_path = serde_json::to_string(&text_cfg.display().to_string()).expect("text"),
    );

    let cfg = write_plugin(&dir, "mytools.agent.js", &script);
    let mgr = PluginManager::new(Some(dir.path().to_path_buf()));
    mgr.reload(&[cfg]);

    assert!(!mgr.sidecar.is_running(), "agent plugins must never spawn Bun sidecar");
    let custom = mgr.custom_agents();
    assert_eq!(custom.len(), 2);
    assert_eq!(mgr.statuses()[0].agents.len(), 2);

    let wm = WiringManager::with_manifest_path(dir.path().join("wiring.json"));
    let json_spec = mgr.find_custom_agent("my-json-tool").expect("json spec");
    let st_j = wm
        .connect_custom(
            &json_spec,
            &ConnectOptions { gateway_url: "http://127.0.0.1:8787".into(), api_key: Some("k1".into()), model: Some("group/fast".into()), ..Default::default() },
            Some(&mgr),
        )
        .expect("connect json");
    assert_eq!(st_j.state, WireState::Connected);
    assert_eq!(st_j.plugin.as_deref(), Some("mytools"));
    assert!(std::fs::read_to_string(&json_cfg).expect("read").contains("\"url\": \"http://127.0.0.1:8787/v1\""));
    wm.disconnect_custom(&json_spec, None, Some(&mgr)).expect("disconnect json");
    assert!(!std::fs::read_to_string(&json_cfg).expect("read").contains("endpoint"));

    let yaml_spec = mgr.find_custom_agent("my-yaml-tool").expect("yaml spec");
    let st_y = wm
        .connect_custom(
            &yaml_spec,
            &ConnectOptions { gateway_url: "http://127.0.0.1:8787".into(), ..Default::default() },
            Some(&mgr),
        )
        .expect("connect yaml");
    assert_eq!(st_y.state, WireState::Connected);
    assert!(std::fs::read_to_string(&text_cfg).expect("read").contains("sparrow_url: http://127.0.0.1:8787/v1"));
    std::fs::write(&text_cfg, "theme: dark\n").expect("tamper");
    assert_eq!(wm.status_custom(&yaml_spec, None, Some(&mgr)).expect("status").state, WireState::Drifted);
    wm.disconnect_custom(&yaml_spec, None, Some(&mgr)).expect("disconnect yaml");
    assert_eq!(std::fs::read_to_string(&text_cfg).expect("read"), "theme: dark\n");
}
