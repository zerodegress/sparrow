use std::collections::HashMap;
use std::time::Duration;

use serde_json::json;
use sparrow_core::{PluginConfig, PluginKind};
use sparrow_plugin_runtime::{PluginManager, SidecarFetchRequest, SidecarManager, SidecarTransport};
use tempfile::TempDir;

const MOCK_OPENCODE_PLUGIN: &str = r#"
export const MockSubPlugin = async (input) => {
  return {
    async config(cfg) {
      cfg.provider = cfg.provider || {};
      cfg.provider["mock-sub"] = {
        name: "Mock Subscription",
        npm: "@ai-sdk/openai-compatible",
        options: { baseURL: "https://mock.invalid/v1" },
        models: { "mock-fast": {}, "mock-smart": {} },
      };
    },
    auth: {
      provider: "mock-sub",
      methods: [
        {
          type: "oauth",
          label: "Mock OAuth",
          async authorize() {
            return {
              url: "https://mock.invalid/oauth",
              instructions: "paste code",
              method: "code",
              async callback(code) {
                return { type: "success", access: "tok-" + code, refresh: "ref-" + code, expires: Date.now() + 3600_000 };
              },
            };
          },
        },
        { type: "api", label: "API Key" },
      ],
      async loader(getAuth) {
        const auth = getAuth();
        return {
          apiKey: auth?.key || auth?.access || "none",
          async fetch(url, init) {
            const parsed = JSON.parse(String(init?.body || "{}"));
            const authHeader = new Headers(init?.headers).get("authorization") || "";
            if (parsed.stream) {
              const body = [
                'data: {"id":"1","choices":[{"index":0,"delta":{"content":"hi from "}}]}\n\n',
                'data: {"id":"1","choices":[{"index":0,"delta":{"content":"' + authHeader + '"}}]}\n\n',
                'data: [DONE]\n\n',
              ].join("");
              return new Response(body, { status: 200, headers: { "content-type": "text/event-stream" } });
            }
            return new Response(JSON.stringify({ url, authHeader, model: parsed.model }), {
              status: 200,
              headers: { "content-type": "application/json" },
            });
          },
        };
      },
    },
  };
};
"#;

#[tokio::test]
async fn zero_overhead_when_only_middleware_or_empty() {
    let dir = TempDir::new().expect("tempdir");
    let mw = dir.path().join("only.middleware.js");
    std::fs::write(&mw, "export function onRequest(b) { return b; }").expect("write");

    let mgr = PluginManager::new(Some(dir.path().to_path_buf()));
    assert!(!mgr.sidecar.is_running());
    assert!(!mgr.sidecar.status().running);

    mgr.reload(&[PluginConfig {
        id: "only".into(),
        path: mw.display().to_string(),
        kind: PluginKind::Auto,
        enabled: true,
        options: Default::default(),
    }]);
    assert!(!mgr.sidecar.is_running());
    assert!(mgr.sidecar.status().configured_plugins.is_empty());
}

#[tokio::test]
async fn lazy_bun_sidecar_auth_and_streaming_fetch() {
    let dir = TempDir::new().expect("tempdir");
    let plugin_file = dir.path().join("mock-sub.js");
    std::fs::write(&plugin_file, MOCK_OPENCODE_PLUGIN).expect("write");

    let mgr = PluginManager::new(Some(dir.path().to_path_buf()));
    mgr.reload(&[PluginConfig {
        id: "mock-sub".into(),
        path: plugin_file.display().to_string(),
        kind: PluginKind::Provider,
        enabled: true,
        options: Default::default(),
    }]);

    // Must NOT spawn Bun before first sidecar RPC.
    assert!(!mgr.sidecar.is_running(), "sidecar must be lazy");

    let providers = mgr.sidecar.list_providers().await.expect("list providers");
    assert!(mgr.sidecar.is_running());
    assert_eq!(providers.len(), 1);
    assert_eq!(providers[0].id, "mock-sub");
    assert_eq!(providers[0].models.len(), 2);
    assert_eq!(providers[0].auth_methods.len(), 2);

    // OAuth authorize -> callback persists credential with 0600 mode.
    let auth_res = mgr.sidecar.authorize("mock-sub", 0, "work", json!({})).await.expect("authorize");
    assert_eq!(auth_res["ok"], json!(true));
    let session = auth_res["session"].as_str().expect("session");
    let cb = mgr.sidecar.callback(session, "abc123").await.expect("callback");
    assert_eq!(cb["ok"], json!(true));
    assert_eq!(cb["account"], json!("work"));

    let auth_file = dir.path().join("plugin-auth.json");
    assert!(auth_file.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&auth_file).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Streaming SSE fetch through plugin loader.
    let (head, mut rx) = mgr
        .sidecar
        .fetch(
            SidecarFetchRequest {
                provider: "mock-sub".into(),
                account: "work".into(),
                model: "mock-fast".into(),
                url: "https://mock.invalid/v1/chat/completions".into(),
                method: "POST".into(),
                headers: HashMap::new(),
                body: Some(json!({ "model": "mock-fast", "stream": true })),
            },
            Duration::from_secs(5),
        )
        .await
        .expect("fetch");
    assert_eq!(head.status, 200);
    let mut collected = Vec::new();
    while let Some(chunk) = rx.recv().await {
        collected.extend_from_slice(&chunk.expect("chunk"));
    }
    let text = String::from_utf8(collected).expect("utf8");
    assert!(text.contains("hi from ") && text.contains("Bearer tok-abc123"), "{text}");
    assert!(text.contains("data: [DONE]"), "{text}");

    // Disabling all provider plugins shuts down Bun.
    mgr.reload(&[]);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(!mgr.sidecar.is_running());
}

#[cfg(unix)]
#[tokio::test]
async fn sidecar_works_over_uds_transport() {
    let dir = TempDir::new().expect("tempdir");
    let plugin_file = dir.path().join("mock-sub.js");
    std::fs::write(&plugin_file, MOCK_OPENCODE_PLUGIN).expect("write");
    let sock = dir.path().join("sidecar.sock");

    let sidecar = SidecarManager::with_options(
        Some(dir.path().to_path_buf()),
        None,
        "bun".into(),
        SidecarTransport::Uds(sock),
    );
    sidecar.configure(vec![PluginConfig {
        id: "mock-sub".into(),
        path: plugin_file.display().to_string(),
        kind: PluginKind::Provider,
        enabled: true,
        options: Default::default(),
    }]);
    let pong = sidecar.ping().await.expect("ping over uds");
    assert_eq!(pong["ok"], json!(true));
    let provs = sidecar.list_providers().await.expect("providers over uds");
    assert_eq!(provs[0].id, "mock-sub");
    sidecar.shutdown().await;
}
