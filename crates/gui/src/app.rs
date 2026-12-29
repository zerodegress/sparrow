//! Sparrow GPUI desktop thin client (`gpui` + `gpui-component`).

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::tag::Tag;
use gpui_component::{ActiveTheme as _, Sizable as _, Theme, ThemeMode};
use tokio::sync::mpsc;

use crate::client::{
    ConnectionMode, DaemonAttachState, DaemonClient, DashboardSnapshot, GroupMemberItem,
    LocalConfigHint, LocalDaemonSupervisor, RequestEvent, RouteCandidate, SidecarProviderItem,
    TestResult,
};

const PROTOCOLS: [&str; 4] = ["openai_chat", "openai_responses", "anthropic", "gemini"];
const BUILTIN_STRATEGIES: [&str; 4] = ["order", "rotate", "weight", "usage"];
const PLUGIN_KINDS: [&str; 3] = ["auto", "middleware", "provider"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Providers,
    Groups,
    Plugins,
    Wiring,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Providers => "Providers",
            Self::Groups => "Routing Groups",
            Self::Plugins => "Plugins & Sidecar",
            Self::Wiring => "Agent Wiring",
        }
    }
}

pub struct SparrowApp {
    rt: Arc<tokio::runtime::Runtime>,
    supervisor: Arc<LocalDaemonSupervisor>,
    local_hint: LocalConfigHint,
    mode: ConnectionMode,
    attached_label: String,
    tab: Tab,
    dark_mode: bool,
    busy: bool,
    banner: Option<(String, bool)>,

    snapshot: Option<DashboardSnapshot>,
    events: Vec<RequestEvent>,
    event_task: Option<tokio::task::JoinHandle<()>>,
    route_preview: Option<(String, Vec<RouteCandidate>)>,
    test_result: Option<TestResult>,
    discovered_providers: Vec<SidecarProviderItem>,

    // Connection inputs
    url_input: Entity<InputState>,
    token_input: Entity<InputState>,

    // Overview tester
    test_model_input: Entity<InputState>,
    test_prompt_input: Entity<InputState>,

    // Provider form
    prov_id_input: Entity<InputState>,
    prov_base_url_input: Entity<InputState>,
    prov_models_input: Entity<InputState>,
    prov_api_key_input: Entity<InputState>,
    prov_proto_idx: usize,
    prov_strat_idx: usize,

    // Group form
    grp_id_input: Entity<InputState>,
    grp_members_input: Entity<InputState>,
    grp_strat_idx: usize,

    // Plugin form
    plug_id_input: Entity<InputState>,
    plug_path_input: Entity<InputState>,
    plug_kind_idx: usize,
    sidecar_key_input: Entity<InputState>,

    // Wiring form
    wire_gw_input: Entity<InputState>,
    wire_model_input: Entity<InputState>,
}

impl SparrowApp {
    pub fn new(
        rt: Arc<tokio::runtime::Runtime>,
        supervisor: Arc<LocalDaemonSupervisor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hint = LocalConfigHint::load();
        let url_val = hint.base_url.clone();
        let tok_val = hint.admin_token.clone();

        let mk = |placeholder: &str, default: &str, masked: bool, window: &mut Window, cx: &mut Context<Self>| {
            let placeholder = placeholder.to_string();
            let default = default.to_string();
            cx.new(|cx| {
                let st = InputState::new(window, cx).placeholder(placeholder).default_value(default);
                if masked { st.masked(true) } else { st }
            })
        };

        let mut app = Self {
            rt,
            supervisor,
            local_hint: hint,
            mode: ConnectionMode::Local,
            attached_label: "Connecting...".into(),
            tab: Tab::Overview,
            dark_mode: true,
            busy: false,
            banner: None,
            snapshot: None,
            events: Vec::new(),
            event_task: None,
            route_preview: None,
            test_result: None,
            discovered_providers: Vec::new(),
            url_input: mk("http://127.0.0.1:8787", &url_val, false, window, cx),
            token_input: mk("sp-admin-...", &tok_val, true, window, cx),
            test_model_input: mk("group/smart or provider/model", "", false, window, cx),
            test_prompt_input: mk("Probe prompt", "Reply with ok.", false, window, cx),
            prov_id_input: mk("openai", "", false, window, cx),
            prov_base_url_input: mk("https://api.openai.com/v1", "https://api.openai.com/v1", false, window, cx),
            prov_models_input: mk("gpt-4.1, gpt-4.1-mini", "", false, window, cx),
            prov_api_key_input: mk("sk-...", "", true, window, cx),
            prov_proto_idx: 0,
            prov_strat_idx: 0,
            grp_id_input: mk("smart", "", false, window, cx),
            grp_members_input: mk("openai/gpt-4.1, anthropic/claude-sonnet-4-5*2", "", false, window, cx),
            grp_strat_idx: 0,
            plug_id_input: mk("my-plugin", "", false, window, cx),
            plug_path_input: mk("/path/to/plugin.middleware.js", "", false, window, cx),
            plug_kind_idx: 0,
            sidecar_key_input: mk("Plugin API key", "", true, window, cx),
            wire_gw_input: mk("Blank = active gateway URL", "", false, window, cx),
            wire_model_input: mk("group/smart (optional)", "", false, window, cx),
        };
        app.connect_or_start(true, cx);
        app
    }

    fn current_client(&self, cx: &App) -> DaemonClient {
        let url = self.url_input.read(cx).value().to_string();
        let tok = self.token_input.read(cx).value().to_string();
        DaemonClient::new(url, tok)
    }

    fn notify(&mut self, msg: impl Into<String>, is_err: bool, cx: &mut Context<Self>) {
        self.banner = Some((msg.into(), is_err));
        cx.notify();
    }

    fn start_event_stream(&mut self, client: DaemonClient, cx: &mut Context<Self>) {
        if let Some(handle) = self.event_task.take() {
            handle.abort();
        }
        let (tx, mut rx) = mpsc::unbounded_channel::<RequestEvent>();
        let handle = {
            let _guard = self.rt.enter();
            client.spawn_event_stream(tx)
        };
        self.event_task = Some(handle);
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.recv().await {
                if this
                    .update(cx, |app, cx| {
                        app.events.insert(0, ev);
                        if app.events.len() > 80 {
                            app.events.truncate(80);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn connect_or_start(&mut self, auto_start_local: bool, cx: &mut Context<Self>) {
        let client = self.current_client(cx);
        let rt = self.rt.clone();
        let sup = self.supervisor.clone();
        let mode = self.mode;
        let cfg_path = self.local_hint.config_path.clone();
        self.busy = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = rt
                .spawn(async move {
                    let attach = if mode == ConnectionMode::Local && auto_start_local {
                        match sup.ensure_running(&client, cfg_path.as_deref()).await {
                            Ok(st) => Some(st),
                            Err(e) => return Err(e),
                        }
                    } else {
                        if !client.healthz().await {
                            anyhow::bail!("cannot reach daemon at {}", client.base_url);
                        }
                        None
                    };
                    let snap = client.fetch_snapshot().await?;
                    Ok((attach, snap, client))
                })
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("task failed: {e}")));

            let _ = this.update(cx, |app, cx| {
                app.busy = false;
                match result {
                    Ok((attach, snap, client)) => {
                        app.attached_label = match (mode, attach) {
                            (ConnectionMode::Remote, _) => "Remote".into(),
                            (ConnectionMode::Local, Some(DaemonAttachState::StartedByGui)) => "Local (Managed)".into(),
                            (ConnectionMode::Local, _) => "Local (Attached)".into(),
                        };
                        app.discovered_providers = snap.sidecar.cached_providers.clone();
                        app.snapshot = Some(snap);
                        app.banner = None;
                        app.start_event_stream(client, cx);
                    }
                    Err(e) => {
                        app.attached_label = "Disconnected".into();
                        app.notify(format!("Connect error: {e}"), true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let client = self.current_client(cx);
        let rt = self.rt.clone();
        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move { client.fetch_snapshot().await })
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("task failed: {e}")));
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(snap) => {
                        if app.discovered_providers.is_empty() {
                            app.discovered_providers = snap.sidecar.cached_providers.clone();
                        }
                        app.snapshot = Some(snap);
                    }
                    Err(e) => {
                        app.notify(format!("Refresh failed: {e}"), true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_action(
        &mut self,
        ok_msg: &'static str,
        fut_fn: impl FnOnce(DaemonClient) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let client = self.current_client(cx);
        let rt = self.rt.clone();
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    fut_fn(client.clone()).await?;
                    client.fetch_snapshot().await
                })
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("task failed: {e}")));
            let _ = this.update(cx, |app, cx| {
                app.busy = false;
                match res {
                    Ok(snap) => {
                        app.snapshot = Some(snap);
                        app.notify(ok_msg, false, cx);
                    }
                    Err(e) => app.notify(format!("{e}"), true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn all_strategies(&self) -> Vec<String> {
        let mut out: Vec<String> = BUILTIN_STRATEGIES.iter().map(|s| (*s).to_string()).collect();
        if let Some(snap) = &self.snapshot {
            for s in &snap.strategies {
                out.push(s.id.clone());
            }
        }
        out
    }

    fn card(&self, cx: &App) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded(px(10.0))
            .bg(cx.theme().secondary)
            .border_1()
            .border_color(cx.theme().border)
    }

    fn section_title(&self, text: impl Into<SharedString>, cx: &App) -> gpui::Div {
        div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).text_color(cx.theme().foreground).child(text.into())
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = [Tab::Overview, Tab::Providers, Tab::Groups, Tab::Plugins, Tab::Wiring];
        let state_tag = match self.attached_label.as_str() {
            "Disconnected" => Tag::danger().child(self.attached_label.clone()),
            "Remote" => Tag::info().child(self.attached_label.clone()),
            "Connecting..." => Tag::warning().child(self.attached_label.clone()),
            _ => Tag::success().child(self.attached_label.clone()),
        };
        let is_managed = self.supervisor.is_managed();

        div()
            .w(px(230.0))
            .h_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px_2()
                    .py_2()
                    .child(div().text_lg().font_weight(gpui::FontWeight::BOLD).text_color(cx.theme().foreground).child("Sparrow"))
                    .child(state_tag),
            )
            .child(
                div().flex().flex_col().gap_1().mt_2().children(tabs.into_iter().map(|tab| {
                    let active = self.tab == tab;
                    let btn = Button::new(SharedString::from(format!("nav-{}", tab.label())))
                        .label(tab.label())
                        .w_full()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tab = tab;
                            cx.notify();
                        }));
                    if active { btn.primary() } else { btn.ghost() }
                })),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pt_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("btn-refresh")
                            .label("Refresh")
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    )
                    .child(
                        Button::new("btn-reload")
                            .label("Reload Config")
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.run_action("Config reloaded", |c| Box::pin(async move { c.reload_config().await }), cx);
                            })),
                    )
                    .when(is_managed, |d| {
                        d.child(
                            Button::new("btn-stop-daemon")
                                .label("Stop Managed Daemon")
                                .small()
                                .danger()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.supervisor.stop();
                                    this.attached_label = "Disconnected".into();
                                    this.snapshot = None;
                                    this.notify("Stopped managed local daemon", false, cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("btn-theme")
                            .label(if self.dark_mode { "Switch to Light" } else { "Switch to Dark" })
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dark_mode = !this.dark_mode;
                                let mode = if this.dark_mode { ThemeMode::Dark } else { ThemeMode::Light };
                                Theme::change(mode, Some(window), cx);
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_conn_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_5()
            .py_3()
            .bg(cx.theme().secondary)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("mode-local")
                    .label("Local")
                    .small()
                    .when(self.mode == ConnectionMode::Local, |b| b.primary())
                    .when(self.mode != ConnectionMode::Local, |b| b.outline())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.mode = ConnectionMode::Local;
                        let url = this.local_hint.base_url.clone();
                        let tok = this.local_hint.admin_token.clone();
                        this.url_input.update(cx, |s, cx| s.set_value(url, window, cx));
                        this.token_input.update(cx, |s, cx| s.set_value(tok, window, cx));
                        this.connect_or_start(true, cx);
                    })),
            )
            .child(
                Button::new("mode-remote")
                    .label("Remote")
                    .small()
                    .when(self.mode == ConnectionMode::Remote, |b| b.primary())
                    .when(self.mode != ConnectionMode::Remote, |b| b.outline())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.mode = ConnectionMode::Remote;
                        this.notify("Enter remote URL and admin token, then click Connect", false, cx);
                    })),
            )
            .child(div().w(px(260.0)).child(Input::new(&self.url_input).small()))
            .child(div().w(px(220.0)).child(Input::new(&self.token_input).small().mask_toggle()))
            .child(
                Button::new("btn-connect")
                    .label(if self.mode == ConnectionMode::Local { "Attach / Start" } else { "Connect" })
                    .small()
                    .primary()
                    .on_click(cx.listener(|this, _, _, cx| {
                        let auto = this.mode == ConnectionMode::Local;
                        this.connect_or_start(auto, cx);
                    })),
            )
    }

    fn render_overview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let st = self.snapshot.as_ref().map(|s| &s.status);
        let kpi = |label: &'static str, value: String, cx: &App| {
            div()
                .flex_1()
                .min_w(px(150.0))
                .p_4()
                .rounded(px(10.0))
                .bg(cx.theme().secondary)
                .border_1()
                .border_color(cx.theme().border)
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(label))
                .child(div().text_xl().font_weight(gpui::FontWeight::BOLD).mt_1().text_color(cx.theme().foreground).child(value))
        };
        let sidecar_label = if st.is_some_and(|s| s.sidecar_running) { "running" } else { "idle (0 MB)" };

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_xl().font_weight(gpui::FontWeight::BOLD).child("Overview"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .child(kpi("PROVIDERS", st.map(|s| s.providers.to_string()).unwrap_or("-".into()), cx))
                    .child(kpi("GROUPS", st.map(|s| s.groups.to_string()).unwrap_or("-".into()), cx))
                    .child(kpi("REQUESTS", st.map(|s| s.requests_total.to_string()).unwrap_or("-".into()), cx))
                    .child(kpi("BUN SIDECAR", sidecar_label.into(), cx)),
            )
            .child(
                self.card(cx)
                    .child(self.section_title("Connectivity Tester", cx))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(div().w(px(240.0)).child(Input::new(&self.test_model_input).small()))
                            .child(div().flex_1().child(Input::new(&self.test_prompt_input).small()))
                            .child(
                                Button::new("btn-test")
                                    .label("Probe")
                                    .small()
                                    .primary()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let model = this.test_model_input.read(cx).value().to_string();
                                        let prompt = this.test_prompt_input.read(cx).value().to_string();
                                        let client = this.current_client(cx);
                                        let rt = this.rt.clone();
                                        cx.spawn(async move |this, cx| {
                                            let res = rt
                                                .spawn(async move { client.test_connectivity(&model, &prompt).await })
                                                .await
                                                .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
                                            let _ = this.update(cx, |app, cx| {
                                                match res {
                                                    Ok(r) => app.test_result = Some(r),
                                                    Err(e) => app.notify(format!("Test failed: {e}"), true, cx),
                                                }
                                                cx.notify();
                                            });
                                        })
                                        .detach();
                                    })),
                            ),
                    )
                    .when_some(self.test_result.as_ref(), |d, res| {
                        let tag = if res.ok { Tag::success().child("ok") } else { Tag::danger().child("error") };
                        let detail = format!(
                            "{} · {}ms · {}/{}@{} — {}",
                            res.status,
                            res.latency_ms,
                            res.provider,
                            res.upstream_model,
                            res.account,
                            res.preview.clone().or_else(|| res.error.clone()).unwrap_or_default()
                        );
                        d.child(div().flex().flex_row().items_center().gap_2().child(tag).child(div().text_xs().text_color(cx.theme().muted_foreground).child(detail)))
                    })
                    .when_some(self.snapshot.as_ref().filter(|s| !s.models.is_empty()), |d, snap| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("Available models: {}", snap.models.join(", "))),
                        )
                    }),
            )
            .child(
                self.card(cx)
                    .child(self.section_title("Live Request Stream", cx))
                    .when(self.events.is_empty(), |d| {
                        d.child(div().text_xs().text_color(cx.theme().muted_foreground).child("Waiting for gateway requests on /api/v1/events..."))
                    })
                    .children(self.events.iter().take(25).map(|ev| {
                        let status_tag = if ev.status < 400 {
                            Tag::success().child(ev.status.to_string())
                        } else {
                            Tag::danger().child(ev.status.to_string())
                        };
                        let failover = if ev.failed_before.is_empty() {
                            String::new()
                        } else {
                            format!(" (after {})", ev.failed_before.join(", "))
                        };
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .py_1()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(div().text_xs().child(format!("{} -> {}/{}@{}{}", ev.model, ev.provider, ev.upstream_model, ev.account, failover)))
                            .child(div().flex().flex_row().items_center().gap_2().child(status_tag).child(div().text_xs().text_color(cx.theme().muted_foreground).child(format!("{}ms", ev.ms))))
                    })),
            )
    }

    fn render_providers(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let proto = PROTOCOLS[self.prov_proto_idx % PROTOCOLS.len()];
        let strat = BUILTIN_STRATEGIES[self.prov_strat_idx % BUILTIN_STRATEGIES.len()];
        let providers = self.snapshot.as_ref().map(|s| s.providers.as_slice()).unwrap_or(&[]);
        let accounts = self.snapshot.as_ref().map(|s| s.accounts.as_slice()).unwrap_or(&[]);

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_xl().font_weight(gpui::FontWeight::BOLD).child("Providers & Accounts"))
            .child(
                self.card(cx)
                    .child(self.section_title("Add Provider", cx))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(div().w(px(140.0)).child(Input::new(&self.prov_id_input).small()))
                            .child(div().flex_1().child(Input::new(&self.prov_base_url_input).small()))
                            .child(
                                Button::new("cycle-proto")
                                    .label(format!("Protocol: {proto}"))
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.prov_proto_idx = (this.prov_proto_idx + 1) % PROTOCOLS.len();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("cycle-pstrat")
                                    .label(format!("Strategy: {strat}"))
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.prov_strat_idx = (this.prov_strat_idx + 1) % BUILTIN_STRATEGIES.len();
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.prov_models_input).small()))
                            .child(div().w(px(220.0)).child(Input::new(&self.prov_api_key_input).small().mask_toggle()))
                            .child(
                                Button::new("btn-add-provider")
                                    .label("Add Provider")
                                    .small()
                                    .primary()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let id = this.prov_id_input.read(cx).value().to_string();
                                        let base = this.prov_base_url_input.read(cx).value().to_string();
                                        let models: Vec<String> = this
                                            .prov_models_input
                                            .read(cx)
                                            .value()
                                            .split(',')
                                            .map(|s| s.trim().to_string())
                                            .filter(|s| !s.is_empty())
                                            .collect();
                                        let key = this.prov_api_key_input.read(cx).value().to_string();
                                        let proto = PROTOCOLS[this.prov_proto_idx % PROTOCOLS.len()].to_string();
                                        let strat = BUILTIN_STRATEGIES[this.prov_strat_idx % BUILTIN_STRATEGIES.len()].to_string();
                                        this.run_action(
                                            "Provider added",
                                            move |c| Box::pin(async move { c.create_provider(&id, &proto, &base, models, &key, &strat).await }),
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            )
            .child(
                self.card(cx)
                    .child(self.section_title("Configured Providers", cx))
                    .when(providers.is_empty(), |d| d.child(div().text_xs().text_color(cx.theme().muted_foreground).child("No providers configured.")))
                    .children(providers.iter().map(|p| {
                        let pid = p.id.clone();
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .py_2()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(div().text_sm().font_weight(gpui::FontWeight::MEDIUM).child(format!("{} ({})", p.id, p.protocol)))
                                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(format!("{} · models: {}", p.base_url, p.models.join(", ")))),
                            )
                            .child(
                                Button::new(SharedString::from(format!("del-p-{pid}")))
                                    .label("Delete")
                                    .small()
                                    .danger()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let id = pid.clone();
                                        this.run_action("Provider deleted", move |c| Box::pin(async move { c.delete_provider(&id).await }), cx);
                                    })),
                            )
                    })),
            )
            .child(
                self.card(cx)
                    .child(self.section_title("Account Pool Runtime", cx))
                    .children(accounts.iter().map(|a| {
                        let prov = a.provider.clone();
                        let acct = a.account.clone();
                        let status_tag = match a.status.as_str() {
                            "ready" => Tag::success().child("ready"),
                            "cooldown" => Tag::warning().child(format!("cooldown {}s", a.cooldown_remaining_secs)),
                            other => Tag::danger().child(other.to_string()),
                        };
                        let cooling = a.status == "cooldown";
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .py_1()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(div().text_xs().child(format!("{} / {}  ·  req {} / fail {}", a.provider, a.account, a.requests, a.failures)))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(status_tag)
                                    .when(cooling, |d| {
                                        d.child(
                                            Button::new(SharedString::from(format!("rst-{prov}-{acct}")))
                                                .label("Reset")
                                                .small()
                                                .outline()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let (p, a) = (prov.clone(), acct.clone());
                                                    this.run_action("Cooldown reset", move |c| Box::pin(async move { c.reset_account(&p, &a).await }), cx);
                                                })),
                                        )
                                    }),
                            )
                    })),
            )
    }

    fn render_groups(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let strats = self.all_strategies();
        let cur_strat = strats.get(self.grp_strat_idx % strats.len().max(1)).cloned().unwrap_or_else(|| "order".into());
        let groups = self.snapshot.as_ref().map(|s| s.groups.as_slice()).unwrap_or(&[]);

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_xl().font_weight(gpui::FontWeight::BOLD).child("Routing Groups"))
            .child(
                self.card(cx)
                    .child(self.section_title("Create Group", cx))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(div().w(px(160.0)).child(Input::new(&self.grp_id_input).small()))
                            .child(div().flex_1().child(Input::new(&self.grp_members_input).small()))
                            .child(
                                Button::new("cycle-gstrat")
                                    .label(format!("Strategy: {cur_strat}"))
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let len = this.all_strategies().len().max(1);
                                        this.grp_strat_idx = (this.grp_strat_idx + 1) % len;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("btn-add-group")
                                    .label("Create")
                                    .small()
                                    .primary()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let id = this.grp_id_input.read(cx).value().to_string();
                                        let raw_members = this.grp_members_input.read(cx).value().to_string();
                                        let strats = this.all_strategies();
                                        let strat = strats.get(this.grp_strat_idx % strats.len().max(1)).cloned().unwrap_or_else(|| "order".into());
                                        let members: Vec<GroupMemberItem> = raw_members
                                            .split(',')
                                            .filter_map(|part| {
                                                let p = part.trim();
                                                if p.is_empty() {
                                                    return None;
                                                }
                                                let (pm, w) = p.rsplit_once('*').map(|(a, b)| (a, b.parse::<u32>().unwrap_or(1))).unwrap_or((p, 1));
                                                let (provider, model) = pm.split_once('/')?;
                                                Some(GroupMemberItem { provider: provider.into(), model: model.into(), weight: w })
                                            })
                                            .collect();
                                        this.run_action(
                                            "Group created",
                                            move |c| Box::pin(async move { c.create_group(&id, &strat, members).await }),
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            )
            .child(
                self.card(cx)
                    .child(self.section_title("Configured Groups", cx))
                    .when(groups.is_empty(), |d| d.child(div().text_xs().text_color(cx.theme().muted_foreground).child("No routing groups configured.")))
                    .children(groups.iter().map(|g| {
                        let gid = g.id.clone();
                        let gid_prev = g.id.clone();
                        let members_str = g
                            .members
                            .iter()
                            .map(|m| if m.weight > 1 { format!("{}/{}*{}", m.provider, m.model, m.weight) } else { format!("{}/{}", m.provider, m.model) })
                            .collect::<Vec<_>>()
                            .join(" -> ");
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .py_2()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(div().flex().flex_row().items_center().gap_2().child(div().text_sm().font_weight(gpui::FontWeight::MEDIUM).child(format!("group/{}", g.id))).child(Tag::info().child(g.strategy.clone())))
                                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(members_str)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap_2()
                                    .child(
                                        Button::new(SharedString::from(format!("prev-g-{gid_prev}")))
                                            .label("Preview")
                                            .small()
                                            .outline()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let model = format!("group/{gid_prev}");
                                                let client = this.current_client(cx);
                                                let rt = this.rt.clone();
                                                cx.spawn(async move |this, cx| {
                                                    let m = model.clone();
                                                    let res = rt.spawn(async move { client.route_preview(&m).await }).await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
                                                    let _ = this.update(cx, |app, cx| {
                                                        match res {
                                                            Ok(plan) => app.route_preview = Some((model, plan)),
                                                            Err(e) => app.notify(format!("Preview error: {e}"), true, cx),
                                                        }
                                                        cx.notify();
                                                    });
                                                })
                                                .detach();
                                            })),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!("del-g-{gid}")))
                                            .label("Delete")
                                            .small()
                                            .danger()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let id = gid.clone();
                                                this.run_action("Group deleted", move |c| Box::pin(async move { c.delete_group(&id).await }), cx);
                                            })),
                                    ),
                            )
                    }))
                    .when_some(self.route_preview.as_ref(), |d, (model, plan)| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .pt_2()
                                .child(div().text_xs().font_weight(gpui::FontWeight::SEMIBOLD).child(format!("Candidate plan for {model}:")))
                                .children(plan.iter().enumerate().map(|(i, c)| {
                                    div().text_xs().text_color(cx.theme().muted_foreground).child(format!("{}. {}/{}@{} ({})", i + 1, c.provider, c.model, c.account, c.protocol))
                                })),
                        )
                    }),
            )
    }

    fn render_plugins(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = PLUGIN_KINDS[self.plug_kind_idx % PLUGIN_KINDS.len()];
        let plugins = self.snapshot.as_ref().map(|s| s.plugins.as_slice()).unwrap_or(&[]);
        let sidecar = self.snapshot.as_ref().map(|s| &s.sidecar);

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_xl().font_weight(gpui::FontWeight::BOLD).child("Plugins & Bun Sidecar"))
            .child(
                self.card(cx)
                    .child(self.section_title("Add Plugin", cx))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(div().w(px(160.0)).child(Input::new(&self.plug_id_input).small()))
                            .child(div().flex_1().child(Input::new(&self.plug_path_input).small()))
                            .child(
                                Button::new("cycle-pkind")
                                    .label(format!("Kind: {kind}"))
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.plug_kind_idx = (this.plug_kind_idx + 1) % PLUGIN_KINDS.len();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("btn-add-plug")
                                    .label("Add")
                                    .small()
                                    .primary()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let id = this.plug_id_input.read(cx).value().to_string();
                                        let path = this.plug_path_input.read(cx).value().to_string();
                                        let kind = PLUGIN_KINDS[this.plug_kind_idx % PLUGIN_KINDS.len()].to_string();
                                        this.run_action("Plugin added", move |c| Box::pin(async move { c.create_plugin(&id, &path, &kind).await }), cx);
                                    })),
                            ),
                    ),
            )
            .child(
                self.card(cx)
                    .child(self.section_title("Installed Plugins", cx))
                    .when(plugins.is_empty(), |d| d.child(div().text_xs().text_color(cx.theme().muted_foreground).child("No plugins installed.")))
                    .children(plugins.iter().map(|p| {
                        let pid_toggle = p.id.clone();
                        let pid_del = p.id.clone();
                        let next_enabled = !p.enabled;
                        let st_tag = if p.error.is_some() {
                            Tag::danger().child("error")
                        } else if p.enabled {
                            Tag::success().child("enabled")
                        } else {
                            Tag::warning().child("disabled")
                        };
                        let details = format!(
                            "kind: {} · calls: {} ({:.1}µs avg) · fails: {} · {}",
                            p.kind,
                            p.calls,
                            p.avg_micros,
                            p.failures,
                            p.error
                                .clone()
                                .or_else(|| {
                                    let mut parts = p.hooks.clone();
                                    parts.extend(p.strategies.clone());
                                    if parts.is_empty() { None } else { Some(parts.join(", ")) }
                                })
                                .unwrap_or_else(|| p.path.clone())
                        );
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .py_2()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(div().flex().flex_row().items_center().gap_2().child(div().text_sm().font_weight(gpui::FontWeight::MEDIUM).child(p.id.clone())).child(st_tag))
                                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(details)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap_2()
                                    .child(
                                        Button::new(SharedString::from(format!("tog-pl-{pid_toggle}")))
                                            .label(if p.enabled { "Disable" } else { "Enable" })
                                            .small()
                                            .outline()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let id = pid_toggle.clone();
                                                this.run_action("Plugin updated", move |c| Box::pin(async move { c.set_plugin_enabled(&id, next_enabled).await }), cx);
                                            })),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!("del-pl-{pid_del}")))
                                            .label("Remove")
                                            .small()
                                            .danger()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let id = pid_del.clone();
                                                this.run_action("Plugin removed", move |c| Box::pin(async move { c.delete_plugin(&id).await }), cx);
                                            })),
                                    ),
                            )
                    })),
            )
            .child(
                self.card(cx)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(self.section_title("Bun Sidecar", cx))
                                    .child(if sidecar.is_some_and(|s| s.running) {
                                        Tag::success().child("running")
                                    } else {
                                        Tag::secondary().child("idle (0 MB)")
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap_2()
                                    .child(
                                        Button::new("btn-sc-discover")
                                            .label("Discover")
                                            .small()
                                            .outline()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let client = this.current_client(cx);
                                                let rt = this.rt.clone();
                                                cx.spawn(async move |this, cx| {
                                                    let res = rt.spawn(async move { client.sidecar_providers(false).await }).await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
                                                    let _ = this.update(cx, |app, cx| {
                                                        match res {
                                                            Ok(list) => {
                                                                app.discovered_providers = list;
                                                                app.notify("Discovered sidecar providers", false, cx);
                                                            }
                                                            Err(e) => app.notify(format!("Sidecar error: {e}"), true, cx),
                                                        }
                                                        cx.notify();
                                                    });
                                                })
                                                .detach();
                                            })),
                                    )
                                    .child(
                                        Button::new("btn-sc-sync")
                                            .label("Sync to Config")
                                            .small()
                                            .primary()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.run_action("Synced plugin providers", |c| Box::pin(async move { let _ = c.sidecar_providers(true).await?; Ok(()) }), cx);
                                            })),
                                    ),
                            ),
                    )
                    .when(!self.discovered_providers.is_empty(), |d| {
                        d.child(div().w(px(260.0)).child(Input::new(&self.sidecar_key_input).small().mask_toggle()))
                            .children(self.discovered_providers.iter().map(|dp| {
                                let prov_id = dp.id.clone();
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .py_1()
                                    .border_b_1()
                                    .border_color(cx.theme().border)
                                    .child(div().text_xs().child(format!("{} ({}) · models: {}", dp.id, dp.protocol, dp.models.join(", "))))
                                    .child(
                                        Button::new(SharedString::from(format!("sc-key-{prov_id}")))
                                            .label("Save Key")
                                            .small()
                                            .outline()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let key = this.sidecar_key_input.read(cx).value().to_string();
                                                let p = prov_id.clone();
                                                this.run_action("Saved API key", move |c| Box::pin(async move { c.sidecar_set_apikey(&p, "default", &key).await }), cx);
                                            })),
                                    )
                            }))
                    }),
            )
    }

    fn render_wiring(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.snapshot.as_ref().map(|s| s.wiring.as_slice()).unwrap_or(&[]);

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_xl().font_weight(gpui::FontWeight::BOLD).child("Agent Wiring"))
            .child(
                self.card(cx)
                    .child(self.section_title("Target Options", cx))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.wire_gw_input).small()))
                            .child(div().w(px(240.0)).child(Input::new(&self.wire_model_input).small())),
                    ),
            )
            .child(
                self.card(cx)
                    .child(self.section_title("Local Agents", cx))
                    .children(items.iter().map(|w| {
                        let agent_conn = w.agent.clone();
                        let agent_disc = w.agent.clone();
                        let st_tag = match w.state.as_str() {
                            "connected" => Tag::success().child("connected"),
                            "drifted" => Tag::warning().child("drifted"),
                            _ => Tag::secondary().child("disconnected"),
                        };
                        let connected = w.state != "disconnected";
                        let subtitle = if !w.drift_reasons.is_empty() {
                            format!("{} · drift: {}", w.config_path, w.drift_reasons.join("; "))
                        } else {
                            format!("{} · gateway: {}", w.config_path, w.gateway_url.as_deref().unwrap_or("-"))
                        };
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .py_2()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(div().flex().flex_row().items_center().gap_2().child(div().text_sm().font_weight(gpui::FontWeight::MEDIUM).child(w.agent.clone())).child(st_tag))
                                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(subtitle)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap_2()
                                    .child(
                                        Button::new(SharedString::from(format!("wc-{agent_conn}")))
                                            .label("Connect")
                                            .small()
                                            .primary()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let gw = this.wire_gw_input.read(cx).value().to_string();
                                                let model = this.wire_model_input.read(cx).value().to_string();
                                                let gw_opt = if gw.trim().is_empty() { None } else { Some(gw.trim().to_string()) };
                                                let m_opt = if model.trim().is_empty() { None } else { Some(model.trim().to_string()) };
                                                let agent = agent_conn.clone();
                                                this.run_action("Agent connected", move |c| Box::pin(async move { c.connect_wiring(&agent, gw_opt, m_opt).await }), cx);
                                            })),
                                    )
                                    .when(connected, |d| {
                                        d.child(
                                            Button::new(SharedString::from(format!("wd-{agent_disc}")))
                                                .label("Disconnect")
                                                .small()
                                                .danger()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let agent = agent_disc.clone();
                                                    this.run_action("Agent disconnected", move |c| Box::pin(async move { c.disconnect_wiring(&agent).await }), cx);
                                                })),
                                        )
                                    }),
                            )
                    })),
            )
    }
}

impl Render for SparrowApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_row()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.render_conn_bar(cx))
                    .when_some(self.banner.as_ref(), |d, (msg, is_err)| {
                        let color = if *is_err { cx.theme().danger } else { cx.theme().success };
                        d.child(
                            div()
                                .px_5()
                                .py_2()
                                .border_b_1()
                                .border_color(cx.theme().border)
                                .text_xs()
                                .text_color(color)
                                .child(msg.clone()),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .overflow_y_scrollbar()
                            .p_6()
                            .child(match self.tab {
                                Tab::Overview => self.render_overview(cx).into_any_element(),
                                Tab::Providers => self.render_providers(cx).into_any_element(),
                                Tab::Groups => self.render_groups(cx).into_any_element(),
                                Tab::Plugins => self.render_plugins(cx).into_any_element(),
                                Tab::Wiring => self.render_wiring(cx).into_any_element(),
                            }),
                    ),
            )
    }
}
