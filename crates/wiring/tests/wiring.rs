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

#[test]
fn dsh_and_dsbot_cordis_yaml_roundtrip_and_drift() {
    let dir = TempDir::new().expect("tempdir");
    let home = dir.path().join("dsh-home");
    let patch = home.join("profiles").join("web").join("cordis.patch.yml");
    let env_file = home.join(".env");
    let creds_file = home.join(".credentials.yaml");
    let manifest = dir.path().join("wiring.json");

    let original_patch = r#"# User DSH patch comment
- id: agent-loop
  config:
    agents:
      - id: main
        cwd: !!js process.cwd()

- id: llm-pi-ai
  config:
    providers:
      my-custom:
        displayName: Custom
        baseURL: "https://custom.example/v1"
"#;
    std::fs::create_dir_all(patch.parent().expect("parent")).expect("mkdir");
    std::fs::write(&patch, original_patch).expect("write patch");
    std::fs::write(&env_file, "OTHER_VAR=keep\n").expect("write env");
    std::fs::write(&creds_file, "version: 1\nrefs:\n  OTHER_KEY: \"keep-secret\"\n").expect("write creds");

    let mgr = WiringManager::with_manifest_path(manifest);
    let st = mgr
        .connect(
            AgentKind::Dsh,
            &ConnectOptions {
                gateway_url: "http://127.0.0.1:8787".into(),
                api_key: Some("sk-dsh-test".into()),
                model: Some("group/daily".into()),
                available_models: vec!["group/daily".into(), "deepseek/deepseek-chat".into()],
                config_path: Some(patch.clone()),
                ..Default::default()
            },
        )
        .expect("connect dsh");
    assert_eq!(st.state, WireState::Connected);
    assert_eq!(st.agent, "dsh");
    assert_eq!(st.name, "DeepSeek Harness");

    let wired = std::fs::read_to_string(&patch).expect("read wired");
    assert!(wired.contains("# User DSH patch comment"));
    assert!(wired.contains("cwd: !!js process.cwd()"));
    assert!(wired.contains("my-custom:"));
    assert!(wired.contains("sparrow: # sparrow"));
    assert!(wired.contains("apiKeyEnv: SPARROW_GATEWAY_KEY"));
    assert!(wired.contains("baseURL: \"http://127.0.0.1:8787/v1\""));
    assert!(wired.contains("- id: agent-default-model # sparrow"));

    let env_txt = std::fs::read_to_string(&env_file).expect("read env");
    assert!(env_txt.contains("OTHER_VAR=keep"));
    assert!(env_txt.contains("SPARROW_GATEWAY_KEY=sk-dsh-test"));

    let creds_txt = std::fs::read_to_string(&creds_file).expect("read creds");
    assert!(creds_txt.contains("OTHER_KEY: \"keep-secret\""));
    assert!(creds_txt.contains("SPARROW_GATEWAY_KEY: \"sk-dsh-test\""));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&creds_file).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Credential drift triggers drifted state.
    std::fs::write(&creds_file, creds_txt.replace("sk-dsh-test", "wrong")).expect("drift creds");
    assert_eq!(mgr.status(AgentKind::Dsh, Some(&patch)).expect("status").state, WireState::Drifted);

    // Disconnect restores everything cleanly.
    let after = mgr.disconnect(AgentKind::Dsh, Some(&patch)).expect("disconnect");
    assert_eq!(after.state, WireState::Disconnected);
    let restored = std::fs::read_to_string(&patch).expect("read restored");
    assert!(restored.contains("my-custom:"));
    assert!(restored.contains("cwd: !!js process.cwd()"));
    assert!(!restored.contains("sparrow: # sparrow"));
    assert!(!restored.contains("agent-default-model"));
    assert!(!std::fs::read_to_string(&env_file).expect("env").contains("SPARROW_GATEWAY_KEY"));
    assert!(!std::fs::read_to_string(&creds_file).expect("creds").contains("SPARROW_GATEWAY_KEY"));

    // DS-Bot fresh file creation roundtrip.
    let dsbot_patch = dir.path().join("dsbot").join("profiles").join("ds-bot").join("cordis.patch.yml");
    let st_bot = mgr
        .connect(
            AgentKind::DsBot,
            &ConnectOptions {
                gateway_url: "http://127.0.0.1:8787".into(),
                api_key: Some("sk-bot".into()),
                model: Some("deepseek/deepseek-reasoner".into()),
                config_path: Some(dsbot_patch.clone()),
                ..Default::default()
            },
        )
        .expect("connect ds-bot");
    assert_eq!(st_bot.state, WireState::Connected);
    assert_eq!(st_bot.agent, "ds-bot");
    assert_eq!(st_bot.name, "DS Bot");
    assert!(dsbot_patch.exists());
    mgr.disconnect(AgentKind::DsBot, Some(&dsbot_patch)).expect("disconnect ds-bot");
}

#[test]
fn custom_declarative_json_toml_env_and_text_agent_roundtrip() {
    use sparrow_wiring::{CustomAgentFields, CustomAgentFormat, CustomAgentHooks, CustomAgentSpec};
    use std::collections::BTreeMap;

    struct MarkerHooks;
    impl CustomAgentHooks for MarkerHooks {
        fn connect(&self, _agent_id: &str, current: &str, opts_json: &str) -> Result<(String, Option<String>), String> {
            let v: serde_json::Value = serde_json::from_str(opts_json).map_err(|e| e.to_string())?;
            let url = v["baseUrl"].as_str().unwrap_or("");
            let marker = format!("endpoint: {url}");
            Ok((format!("{current}\n# sparrow\n{marker}\n"), Some(marker)))
        }
        fn disconnect(&self, _agent_id: &str, current: &str, previous: Option<&str>) -> Result<String, String> {
            Ok(previous.map(str::to_string).unwrap_or_else(|| current.replace("# sparrow\n", "")))
        }
        fn check(&self, _agent_id: &str, current: &str, state_json: &str) -> Result<Vec<String>, String> {
            let v: serde_json::Value = serde_json::from_str(state_json).map_err(|e| e.to_string())?;
            let exp = v["expectedText"].as_str().unwrap_or("");
            if current.contains(exp) { Ok(vec![]) } else { Ok(vec!["marker missing".into()]) }
        }
    }

    let dir = TempDir::new().expect("tempdir");
    let mgr = WiringManager::with_manifest_path(dir.path().join("wiring.json"));

    // 1. JSON declarative
    let jpath = dir.path().join("custom.json");
    std::fs::write(&jpath, "{\n  \"keep\": true\n}\n").expect("write");
    let jspec = CustomAgentSpec {
        id: "my-json".into(),
        name: "My JSON Agent".into(),
        description: None,
        color: Some("#112233".into()),
        glyph: Some("MJ".into()),
        plugin: "test".into(),
        config_path: jpath.display().to_string(),
        binary: None,
        format: CustomAgentFormat::Json,
        base_url_suffix: "/v1".into(),
        fields: Some(CustomAgentFields {
            base_url: Some("api.baseUrl".into()),
            api_key: Some("api.key".into()),
            model: Some("model".into()),
            extra: BTreeMap::new(),
        }),
        has_connect_hook: false,
        has_disconnect_hook: false,
        has_check_hook: false,
    };
    let st = mgr
        .connect_custom(
            &jspec,
            &ConnectOptions { gateway_url: "http://127.0.0.1:8787".into(), api_key: Some("sk-1".into()), model: Some("m1".into()), ..Default::default() },
            None,
        )
        .expect("connect json");
    assert_eq!(st.state, WireState::Connected);
    let txt = std::fs::read_to_string(&jpath).expect("read");
    assert!(txt.contains("\"baseUrl\": \"http://127.0.0.1:8787/v1\""));
    assert!(txt.contains("\"keep\": true"));
    mgr.disconnect_custom(&jspec, None, None).expect("disconnect json");
    assert!(!std::fs::read_to_string(&jpath).expect("read").contains("baseUrl"));

    // 2. TOML declarative
    let tpath = dir.path().join("custom.toml");
    std::fs::write(&tpath, "# comment\nkeep = true\n").expect("write");
    let tspec = CustomAgentSpec { id: "my-toml".into(), format: CustomAgentFormat::Toml, config_path: tpath.display().to_string(), ..jspec.clone() };
    mgr.connect_custom(
        &tspec,
        &ConnectOptions { gateway_url: "http://127.0.0.1:8787".into(), api_key: Some("sk-2".into()), model: Some("m2".into()), ..Default::default() },
        None,
    )
    .expect("connect toml");
    assert!(std::fs::read_to_string(&tpath).expect("read").contains("# comment"));
    mgr.disconnect_custom(&tspec, None, None).expect("disconnect toml");
    assert!(!std::fs::read_to_string(&tpath).expect("read").contains("baseUrl"));

    // 3. ENV declarative
    let epath = dir.path().join("custom.env");
    std::fs::write(&epath, "KEEP=yes\n").expect("write");
    let espec = CustomAgentSpec {
        id: "my-env".into(),
        format: CustomAgentFormat::Env,
        config_path: epath.display().to_string(),
        fields: Some(CustomAgentFields {
            base_url: Some("MY_BASE_URL".into()),
            api_key: Some("MY_API_KEY".into()),
            model: Some("MY_MODEL".into()),
            extra: BTreeMap::new(),
        }),
        ..jspec.clone()
    };
    mgr.connect_custom(
        &espec,
        &ConnectOptions { gateway_url: "http://127.0.0.1:8787".into(), api_key: Some("sk-3".into()), model: Some("m3".into()), ..Default::default() },
        None,
    )
    .expect("connect env");
    assert!(std::fs::read_to_string(&epath).expect("read").contains("MY_BASE_URL=http://127.0.0.1:8787/v1"));
    mgr.disconnect_custom(&espec, None, None).expect("disconnect env");
    assert!(!std::fs::read_to_string(&epath).expect("read").contains("MY_BASE_URL"));

    // 4. Text hook agent
    let xpath = dir.path().join("custom.yml");
    std::fs::write(&xpath, "keep: true\n").expect("write");
    let xspec = CustomAgentSpec {
        id: "my-text".into(),
        format: CustomAgentFormat::Text,
        config_path: xpath.display().to_string(),
        fields: None,
        has_connect_hook: true,
        has_disconnect_hook: true,
        has_check_hook: true,
        ..jspec
    };
    let hooks = MarkerHooks;
    let stx = mgr
        .connect_custom(&xspec, &ConnectOptions { gateway_url: "http://127.0.0.1:8787".into(), ..Default::default() }, Some(&hooks))
        .expect("connect text");
    assert_eq!(stx.state, WireState::Connected);
    assert!(std::fs::read_to_string(&xpath).expect("read").contains("endpoint: http://127.0.0.1:8787/v1"));
    std::fs::write(&xpath, "keep: true\n").expect("tamper");
    assert_eq!(mgr.status_custom(&xspec, None, Some(&hooks)).expect("status").state, WireState::Drifted);
    mgr.disconnect_custom(&xspec, None, Some(&hooks)).expect("disconnect text");
    assert_eq!(std::fs::read_to_string(&xpath).expect("read"), "keep: true\n");
}
