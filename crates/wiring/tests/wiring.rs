use sparrow_wiring::{AgentKind, ConnectOptions, WireState, WiringManager};
use tempfile::TempDir;

#[test]
fn claude_format_preserving_roundtrip_and_drift() {
    let dir = TempDir::new().expect("tempdir");
    let cfg = dir.path().join("settings.json");
    let manifest = dir.path().join("wiring.json");
    let original = r#"{
  // user comment must survive
  "permissions": {
    "allow": ["Bash(ls)"]
  },
  "model": "claude-sonnet-4-20250514",
  "env": {
    "CUSTOM_FLAG": "1",
    "ANTHROPIC_BASE_URL": "https://api.anthropic.com"
  }
}
"#;
    std::fs::write(&cfg, original).expect("write");

    let mgr = WiringManager::with_manifest_path(manifest);
    let st = mgr
        .connect(
            AgentKind::Claude,
            &ConnectOptions {
                gateway_url: "http://127.0.0.1:8787".into(),
                api_key: Some("sk-local".into()),
                model: Some("group/smart".into()),
                sonnet: Some("anthropic/claude-sonnet-4-5".into()),
                config_path: Some(cfg.clone()),
                ..Default::default()
            },
        )
        .expect("connect");
    assert_eq!(st.state, WireState::Connected);
    let wired = std::fs::read_to_string(&cfg).expect("read");
    assert!(wired.contains("// user comment must survive"));
    assert!(wired.contains("\"CUSTOM_FLAG\": \"1\""));
    assert!(wired.contains("\"ANTHROPIC_BASE_URL\": \"http://127.0.0.1:8787\""));
    assert!(wired.contains("\"model\": \"group/smart\""));

    // User adds an unrelated setting while wired.
    let edited = wired.replace("\"CUSTOM_FLAG\": \"1\"", "\"CUSTOM_FLAG\": \"2\"");
    std::fs::write(&cfg, &edited).expect("write");
    assert_eq!(mgr.status(AgentKind::Claude, Some(&cfg)).expect("status").state, WireState::Connected);

    // Re-connect to a remote container gateway URL; original `previous` must be preserved.
    let st2 = mgr
        .connect(
            AgentKind::Claude,
            &ConnectOptions {
                gateway_url: "https://gw.example.com".into(),
                api_key: Some("sk-remote".into()),
                model: Some("group/fast".into()),
                config_path: Some(cfg.clone()),
                ..Default::default()
            },
        )
        .expect("reconnect");
    assert_eq!(st2.state, WireState::Connected);
    assert_eq!(st2.gateway_url.as_deref(), Some("https://gw.example.com"));

    // Simulate drift.
    let drifted = std::fs::read_to_string(&cfg).expect("read").replace("https://gw.example.com", "https://other.invalid");
    std::fs::write(&cfg, drifted).expect("write");
    let dst = mgr.status(AgentKind::Claude, Some(&cfg)).expect("status");
    assert_eq!(dst.state, WireState::Drifted);
    assert!(!dst.drift_reasons.is_empty());

    // Disconnect restores original pre-first-connect values while keeping user's CUSTOM_FLAG=2 and comments.
    let after = mgr.disconnect(AgentKind::Claude, Some(&cfg)).expect("disconnect");
    assert_eq!(after.state, WireState::Disconnected);
    let restored = std::fs::read_to_string(&cfg).expect("read");
    assert!(restored.contains("// user comment must survive"));
    assert!(restored.contains("\"CUSTOM_FLAG\": \"2\""));
    assert!(restored.contains("\"ANTHROPIC_BASE_URL\": \"https://api.anthropic.com\""));
    assert!(restored.contains("\"model\": \"claude-sonnet-4-20250514\""));
    assert!(!restored.contains("ANTHROPIC_AUTH_TOKEN"));
    assert!(!restored.contains("ANTHROPIC_DEFAULT_SONNET_MODEL"));
}

#[test]
fn codex_toml_format_preserving_roundtrip() {
    let dir = TempDir::new().expect("tempdir");
    let cfg = dir.path().join("config.toml");
    let manifest = dir.path().join("wiring.json");
    let original = r#"# User's Codex config
model = "gpt-4.1"
# Keep this comment
approval_mode = "suggest"

[profiles.work]
model = "o3"
"#;
    std::fs::write(&cfg, original).expect("write");

    let mgr = WiringManager::with_manifest_path(manifest);
    let st = mgr
        .connect(
            AgentKind::Codex,
            &ConnectOptions {
                gateway_url: "http://127.0.0.1:8787".into(),
                api_key: Some("sk-codex".into()),
                model: Some("group/smart".into()),
                config_path: Some(cfg.clone()),
                ..Default::default()
            },
        )
        .expect("connect");
    assert_eq!(st.state, WireState::Connected);
    let wired = std::fs::read_to_string(&cfg).expect("read");
    assert!(wired.contains("# User's Codex config"));
    assert!(wired.contains("# Keep this comment"));
    assert!(wired.contains("[profiles.work]"));
    assert!(wired.contains("model_provider = \"sparrow\""));
    assert!(wired.contains("base_url = \"http://127.0.0.1:8787/v1\""));
    assert!(wired.contains("wire_api = \"responses\""));

    // Drift detection.
    let drifted = wired.replace("wire_api = \"responses\"", "wire_api = \"chat\"");
    std::fs::write(&cfg, drifted).expect("write");
    assert_eq!(mgr.status(AgentKind::Codex, Some(&cfg)).expect("status").state, WireState::Drifted);

    // Disconnect restores original.
    let after = mgr.disconnect(AgentKind::Codex, Some(&cfg)).expect("disconnect");
    assert_eq!(after.state, WireState::Disconnected);
    let restored = std::fs::read_to_string(&cfg).expect("read");
    assert!(restored.contains("# User's Codex config"));
    assert!(restored.contains("# Keep this comment"));
    assert!(restored.contains("model = \"gpt-4.1\""));
    assert!(!restored.contains("model_provider"));
    assert!(!restored.contains("[model_providers.sparrow]"));
    assert!(!restored.contains("[model_providers]"));
}

#[test]
fn opencode_jsonc_format_preserving_roundtrip() {
    let dir = TempDir::new().expect("tempdir");
    let cfg = dir.path().join("opencode.jsonc");
    let manifest = dir.path().join("wiring.json");
    let original = r#"{
  // OpenCode user config
  "theme": "dark",
  "share": "disabled", // trailing comma below
}
"#;
    std::fs::write(&cfg, original).expect("write");

    let mgr = WiringManager::with_manifest_path(manifest);
    let st = mgr
        .connect(
            AgentKind::OpenCode,
            &ConnectOptions {
                gateway_url: "https://sparrow.internal:8787".into(),
                api_key: Some("sk-oc".into()),
                model: Some("group/smart".into()),
                small_model: Some("openai/gpt-4.1-mini".into()),
                available_models: vec!["group/smart".into(), "openai/gpt-4.1-mini".into()],
                config_path: Some(cfg.clone()),
                ..Default::default()
            },
        )
        .expect("connect");
    assert_eq!(st.state, WireState::Connected);
    let wired = std::fs::read_to_string(&cfg).expect("read");
    assert!(wired.contains("// OpenCode user config"));
    assert!(wired.contains("\"theme\": \"dark\""));
    assert!(wired.contains("\"model\": \"sparrow/group/smart\""));
    assert!(wired.contains("\"baseURL\": \"https://sparrow.internal:8787/v1\""));

    let after = mgr.disconnect(AgentKind::OpenCode, Some(&cfg)).expect("disconnect");
    assert_eq!(after.state, WireState::Disconnected);
    let restored = std::fs::read_to_string(&cfg).expect("read");
    assert!(restored.contains("// OpenCode user config"));
    assert!(restored.contains("\"theme\": \"dark\""));
    assert!(!restored.contains("\"provider\""));
    assert!(!restored.contains("\"small_model\""));
}
