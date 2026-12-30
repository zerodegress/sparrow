//! Sparrow GPUI desktop thin client (`gpui` + `gpui-component`), styled after Magpie.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Rgba, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px, rgb, rgba,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::switch::Switch;
use gpui_component::{Sizable as _, Theme, ThemeMode};
use tokio::sync::mpsc;

use crate::client::{
    AccountConfigItem, ConnectionMode, DaemonAttachState, DaemonClient, DashboardSnapshot,
    GroupItem, GroupMemberItem, LocalConfigHint, LocalDaemonSupervisor, ProviderItem, RequestEvent,
    RouteCandidate, SidecarProviderItem, TestResult,
};
use crate::presets::{
    Lang, PRESETS, PresetCategory, ProviderPreset, agent_meta, agent_meta_for, extract_host,
    format_duration, humanize_group, lookup_provider_meta, protocol_label, strategy_desc,
    strategy_label,
};

const PROTOCOLS: [&str; 4] = ["openai_chat", "openai_responses", "anthropic", "gemini"];
const BUILTIN_STRATEGIES: [&str; 4] = ["order", "rotate", "weight", "usage"];
const PLUGIN_KINDS: [&str; 3] = ["auto", "middleware", "provider"];

/// Exact Magpie neutral surface palette for both Dark and Light modes.
#[derive(Clone, Copy)]
struct Palette {
    bg: Rgba,
    card: Rgba,
    card_2: Rgba,
    pill: Rgba,
    seg_track: Rgba,
    seg_thumb: Rgba,
    line: Rgba,
    line_2: Rgba,
    fg: Rgba,
    fg_2: Rgba,
    muted: Rgba,
    faint: Rgba,
    accent: Rgba,
    accent_soft: Rgba,
    green: Rgba,
    green_soft: Rgba,
    amber: Rgba,
    red: Rgba,
    red_soft: Rgba,
    switch_on: Rgba,
}

impl Palette {
    fn for_mode(dark: bool) -> Self {
        if dark {
            Self {
                bg: rgb(0x1a1a1e),
                card: rgb(0x232327),
                card_2: rgb(0x1f1f23),
                pill: rgb(0x2d2d33),
                seg_track: rgba(0xffffff0a),
                seg_thumb: rgba(0xffffff24),
                line: rgb(0x333339),
                line_2: rgb(0x2c2c32),
                fg: rgb(0xededf1),
                fg_2: rgb(0xb9b9c1),
                muted: rgb(0x9c9ca6),
                faint: rgb(0x787882),
                accent: rgb(0xa5b4fc),
                accent_soft: rgb(0x2b2c47),
                green: rgb(0x6fd99b),
                green_soft: rgb(0x1e3a2b),
                amber: rgb(0xf2b544),
                red: rgb(0xf28b82),
                red_soft: rgb(0x45272a),
                switch_on: rgb(0xededf1),
            }
        } else {
            Self {
                bg: rgb(0xf4f4f6),
                card: rgb(0xffffff),
                card_2: rgb(0xf9f9fb),
                pill: rgb(0xf1f1f4),
                seg_track: rgb(0xe6e6eb),
                seg_thumb: rgb(0xffffff),
                line: rgb(0xe3e3e8),
                line_2: rgb(0xececf0),
                fg: rgb(0x1c1c21),
                fg_2: rgb(0x4b4b53),
                muted: rgb(0x68686f),
                faint: rgb(0x84848d),
                accent: rgb(0x4f46e5),
                accent_soft: rgb(0xeeedfd),
                green: rgb(0x189a58),
                green_soft: rgb(0xe4f6ec),
                amber: rgb(0xb45309),
                red: rgb(0xc13232),
                red_soft: rgb(0xfbe9e9),
                switch_on: rgb(0x1c1c21),
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Agents,
    Providers,
    Routing,
    Gateway,
    Plugins,
    Settings,
}

impl Tab {
    fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::Agents, _) => "Agent",
            (Self::Providers, Lang::Zh) => "供应商",
            (Self::Providers, Lang::En) => "Providers",
            (Self::Routing, Lang::Zh) => "路由",
            (Self::Routing, Lang::En) => "Routing",
            (Self::Gateway, Lang::Zh) => "网关",
            (Self::Gateway, Lang::En) => "Gateway",
            (Self::Plugins, Lang::Zh) => "插件",
            (Self::Plugins, Lang::En) => "Plugins",
            (Self::Settings, Lang::Zh) => "设置",
            (Self::Settings, Lang::En) => "Settings",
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
    prev_tab: Tab,
    dark_mode: bool,
    lang: Lang,
    busy: bool,
    banner: Option<(String, bool)>,

    snapshot: Option<DashboardSnapshot>,
    events: Vec<RequestEvent>,
    event_task: Option<tokio::task::JoinHandle<()>>,
    discovered_providers: Vec<SidecarProviderItem>,

    // Agents view state
    agent_picker_open: Option<String>,
    agent_draft_models: HashMap<String, String>,
    show_remote_override: bool,
    wire_gw_input: Entity<InputState>,
    picker_search_input: Entity<InputState>,

    // Providers view state
    expanded_provider: Option<String>,
    edit_prov_draft: Option<ProviderItem>,
    edit_prov_proto_idx: usize,
    edit_prov_strat_idx: usize,
    edit_prov_model_input: Entity<InputState>,
    edit_prov_acc_id_input: Entity<InputState>,
    edit_prov_acc_key_input: Entity<InputState>,
    edit_prov_base_url_input: Entity<InputState>,
    provider_test_result: Option<(String, TestResult)>,

    // Add Provider catalog & preset sheet
    show_catalog: bool,
    picked_preset: Option<&'static ProviderPreset>,
    catalog_search_input: Entity<InputState>,
    add_prov_id_input: Entity<InputState>,
    add_prov_url_input: Entity<InputState>,
    add_prov_key_input: Entity<InputState>,
    add_prov_model_input: Entity<InputState>,
    add_prov_models: Vec<String>,
    add_prov_proto_idx: usize,

    // Routing view state
    active_group_id: Option<String>,
    route_candidates: Vec<RouteCandidate>,
    editing_group_is_new: bool,
    show_group_builder: bool,
    grp_edit_id_input: Entity<InputState>,
    grp_edit_strat: String,
    grp_edit_members: Vec<GroupMemberItem>,

    // Gateway view state
    test_model_input: Entity<InputState>,
    test_prompt_input: Entity<InputState>,
    test_result: Option<TestResult>,

    // Plugins view state
    show_add_plugin: bool,
    plug_id_input: Entity<InputState>,
    plug_path_input: Entity<InputState>,
    plug_kind_idx: usize,
    sidecar_key_input: Entity<InputState>,

    // Settings connection inputs
    url_input: Entity<InputState>,
    token_input: Entity<InputState>,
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
            attached_label: "连接中...".into(),
            tab: Tab::Agents,
            prev_tab: Tab::Agents,
            dark_mode: true,
            lang: Lang::Zh,
            busy: false,
            banner: None,
            snapshot: None,
            events: Vec::new(),
            event_task: None,
            discovered_providers: Vec::new(),

            agent_picker_open: None,
            agent_draft_models: HashMap::new(),
            show_remote_override: false,
            wire_gw_input: mk("留空使用当前服务地址，如 http://192.168.1.10:8787", "", false, window, cx),
            picker_search_input: mk("筛选，或直接输入模型 ID…", "", false, window, cx),

            expanded_provider: None,
            edit_prov_draft: None,
            edit_prov_proto_idx: 0,
            edit_prov_strat_idx: 0,
            edit_prov_model_input: mk("输入模型 ID 添加", "", false, window, cx),
            edit_prov_acc_id_input: mk("账号 ID", "", false, window, cx),
            edit_prov_acc_key_input: mk("API Key", "", true, window, cx),
            edit_prov_base_url_input: mk("https://api.openai.com/v1", "", false, window, cx),
            provider_test_result: None,

            show_catalog: false,
            picked_preset: None,
            catalog_search_input: mk("查找供应商…", "", false, window, cx),
            add_prov_id_input: mk("openai", "", false, window, cx),
            add_prov_url_input: mk("https://api.openai.com/v1", "", false, window, cx),
            add_prov_key_input: mk("sk-...", "", true, window, cx),
            add_prov_model_input: mk("添加模型 ID", "", false, window, cx),
            add_prov_models: Vec::new(),
            add_prov_proto_idx: 0,

            active_group_id: None,
            route_candidates: Vec::new(),
            editing_group_is_new: true,
            show_group_builder: false,
            grp_edit_id_input: mk("daily-coding", "", false, window, cx),
            grp_edit_strat: "order".into(),
            grp_edit_members: Vec::new(),

            test_model_input: mk("group/smart or provider/model", "", false, window, cx),
            test_prompt_input: mk("测试提示词", "Reply with ok.", false, window, cx),
            test_result: None,

            show_add_plugin: false,
            plug_id_input: mk("my-plugin", "", false, window, cx),
            plug_path_input: mk("/path/to/plugin.middleware.js or my-agent.agent.js", "", false, window, cx),
            plug_kind_idx: 0,
            sidecar_key_input: mk("API Key", "", true, window, cx),

            url_input: mk("http://127.0.0.1:8787", &url_val, false, window, cx),
            token_input: mk("sp-admin-...", &tok_val, true, window, cx),
        };
        app.connect_or_start(true, cx);
        app
    }

    fn p(&self) -> Palette {
        Palette::for_mode(self.dark_mode)
    }

    fn tr<'a>(&self, zh: &'a str, en: &'a str) -> &'a str {
        match self.lang {
            Lang::Zh => zh,
            Lang::En => en,
        }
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

    fn sync_active_group_route(&mut self, cx: &mut Context<Self>) {
        let Some(gid) = self.active_group_id.clone() else {
            self.route_candidates.clear();
            return;
        };
        let client = self.current_client(cx);
        let rt = self.rt.clone();
        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move { client.route_preview(&format!("group/{gid}")).await })
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
            let _ = this.update(cx, |app, cx| {
                if let Ok(list) = res {
                    app.route_candidates = list;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn apply_snapshot(&mut self, snap: DashboardSnapshot, cx: &mut Context<Self>) {
        if self.discovered_providers.is_empty() {
            self.discovered_providers = snap.sidecar.cached_providers.clone();
        }
        let needs_group = self
            .active_group_id
            .as_ref()
            .is_none_or(|gid| !snap.groups.iter().any(|g| &g.id == gid));
        if needs_group {
            self.active_group_id = snap.groups.first().map(|g| g.id.clone());
        }
        self.snapshot = Some(snap);
        self.sync_active_group_route(cx);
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
                            anyhow::bail!("无法连接服务 {}", client.base_url);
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
                            (ConnectionMode::Remote, _) => "远程服务".into(),
                            (ConnectionMode::Local, Some(DaemonAttachState::StartedByGui)) => "本地托管".into(),
                            (ConnectionMode::Local, _) => "本地已连接".into(),
                        };
                        app.apply_snapshot(snap, cx);
                        app.banner = None;
                        app.start_event_stream(client, cx);
                    }
                    Err(e) => {
                        app.attached_label = "未连接".into();
                        app.notify(format!("{e}"), true, cx);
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
                    Ok(snap) => app.apply_snapshot(snap, cx),
                    Err(e) => app.notify(format!("{e}"), true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_action(
        &mut self,
        ok_msg: impl Into<String>,
        fut_fn: impl FnOnce(DaemonClient) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let client = self.current_client(cx);
        let rt = self.rt.clone();
        let ok_msg = ok_msg.into();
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
                        app.apply_snapshot(snap, cx);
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

    fn badge(&self, glyph: impl Into<SharedString>, color: u32, size_px: f32, font_px: f32) -> gpui::Div {
        div()
            .w(px(size_px))
            .h(px(size_px))
            .rounded(px((size_px * 0.27).max(4.0)))
            .bg(rgb(color))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .text_size(px(font_px))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(0xffffff))
            .child(glyph.into())
    }

    fn dot(&self, color: Rgba) -> gpui::Div {
        div().w(px(7.0)).h(px(7.0)).rounded_full().bg(color).flex_shrink_0()
    }

    fn pill(&self, text: impl Into<SharedString>, bg: Rgba, fg: Rgba) -> gpui::Div {
        div()
            .px(px(8.0))
            .py(px(2.0))
            .rounded_full()
            .bg(bg)
            .text_color(fg)
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .child(text.into())
    }

    fn list_card(&self) -> gpui::Div {
        let p = self.p();
        div()
            .flex()
            .flex_col()
            .bg(p.card)
            .border_1()
            .border_color(p.line)
            .rounded(px(12.0))
            .overflow_hidden()
    }

    /* ========================================================================
     * Top Navigation Header (Magpie 48px centered segmented bar)
     * ====================================================================== */

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p();
        let nav_tabs = [Tab::Agents, Tab::Providers, Tab::Routing, Tab::Gateway, Tab::Plugins];
        let dot_color = match self.attached_label.as_str() {
            "未连接" => p.red,
            "连接中..." => p.amber,
            _ => p.green,
        };

        div()
            .h(px(50.0))
            .flex_shrink_0()
            .px(px(18.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .bg(p.bg)
            .border_b_1()
            .border_color(p.line_2)
            // Left: Brand + status dot
            .child(
                div()
                    .w(px(160.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(6.0))
                            .bg(p.fg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.bg)
                            .child("S"),
                    )
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.fg)
                            .child("sparrow"),
                    )
                    .child(self.dot(dot_color)),
            )
            // Center: Segmented Pill Navigation
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .p(px(3.0))
                    .rounded(px(10.0))
                    .bg(p.seg_track)
                    .border_1()
                    .border_color(p.line_2)
                    .children(nav_tabs.into_iter().map(|tab| {
                        let active = self.tab == tab;
                        div()
                            .id(SharedString::from(format!("nav-{}", tab.label(Lang::En))))
                            .px(px(13.0))
                            .py(px(4.0))
                            .rounded(px(7.0))
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                            .text_color(if active { p.fg } else { p.muted })
                            .when(active, |d| d.bg(p.seg_thumb))
                            .hover(|d| d.text_color(p.fg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tab = tab;
                                this.agent_picker_open = None;
                                cx.notify();
                            }))
                            .child(tab.label(self.lang))
                    })),
            )
            // Right: Minimal icon actions
            .child(
                div()
                    .w(px(160.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(4.0))
                    .child(
                        Button::new("hdr-refresh")
                            .label("↻")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    )
                    .child(
                        Button::new("hdr-theme")
                            .label(if self.dark_mode { "☀" } else { "☾" })
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dark_mode = !this.dark_mode;
                                let mode = if this.dark_mode { ThemeMode::Dark } else { ThemeMode::Light };
                                Theme::change(mode, Some(window), cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("hdr-settings")
                            .label("⚙")
                            .small()
                            .when(self.tab == Tab::Settings, |b| b.outline())
                            .when(self.tab != Tab::Settings, |b| b.ghost())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.tab == Tab::Settings {
                                    this.tab = this.prev_tab;
                                } else {
                                    this.prev_tab = this.tab;
                                    this.tab = Tab::Settings;
                                }
                                cx.notify();
                            })),
                    ),
            )
    }

    /* ========================================================================
     * 1. Agents View (Primary Landing Page)
     * ====================================================================== */

    fn render_agents(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p();
        let snap = self.snapshot.as_ref();
        let wiring = snap.map(|s| s.wiring.as_slice()).unwrap_or(&[]);
        let models_count = snap.map(|s| s.models.len()).unwrap_or(0);
        let providers = snap.map(|s| s.providers.as_slice()).unwrap_or(&[]);
        let groups = snap.map(|s| s.groups.as_slice()).unwrap_or(&[]);
        let search_q = self.picker_search_input.read(cx).value().to_string().trim().to_lowercase();

        let lead = self.tr(
            "打开「接入」后，sparrow 中配置的模型会作为 sparrow 供应商出现在 agent 的模型列表里；也可在此直接选模型。",
            "Switch an agent on and the models you set up in sparrow show up as the sparrow provider in its own model list; or pick its model right here.",
        );

        let mut list = self.list_card();
        if wiring.is_empty() {
            list = list.child(
                div()
                    .p(px(28.0))
                    .flex()
                    .justify_center()
                    .text_size(px(12.5))
                    .text_color(p.muted)
                    .child(self.tr("正在连接 daemon 或未检测到 Agent…", "Connecting to daemon or no agents detected…")),
            );
        }

        for (idx, w) in wiring.iter().enumerate() {
            let meta = agent_meta_for(w);
            let is_connected = w.state == "connected";
            let is_drifted = w.state == "drifted";
            let is_on = is_connected || is_drifted;
            let selected = self
                .agent_draft_models
                .get(&w.agent)
                .cloned()
                .or_else(|| w.model.clone())
                .unwrap_or_default();

            let (dot_color, status_text, status_fg) = if is_connected {
                (p.green, self.tr("已接入", "Connected"), p.green)
            } else if is_drifted {
                (p.amber, self.tr("配置已漂移", "Drifted"), p.amber)
            } else if w.installed {
                (p.faint, self.tr("未接入", "Not connected"), p.muted)
            } else {
                (p.faint, self.tr("未安装", "Not installed"), p.faint)
            };

            let desc = if is_drifted && !w.drift_reasons.is_empty() {
                w.drift_reasons.join(", ")
            } else {
                match self.lang {
                    Lang::Zh => meta.desc_zh.clone(),
                    Lang::En => meta.desc_en.clone(),
                }
            };

            let (pill_color, pill_glyph, pill_label) = if selected.is_empty() {
                (0x52525b, "—".to_string(), self.tr("选择模型…", "Pick model…").to_string())
            } else if let Some(gid) = selected.strip_prefix("group/") {
                let first_prov = groups
                    .iter()
                    .find(|g| g.id == gid)
                    .and_then(|g| g.members.first())
                    .map(|m| m.provider.as_str())
                    .unwrap_or("group");
                let pm = lookup_provider_meta(first_prov, "");
                (pm.color, pm.glyph, selected.clone())
            } else if let Some((pid, m)) = selected.split_once('/') {
                let pm = lookup_provider_meta(pid, "");
                (pm.color, pm.glyph, m.to_string())
            } else {
                (0x52525b, "M".to_string(), selected.clone())
            };

            let picker_open = self.agent_picker_open.as_deref() == Some(w.agent.as_str());
            let agent_id_sw = w.agent.clone();
            let agent_id_pk = w.agent.clone();
            let agent_id_rp = w.agent.clone();
            let selected_for_sw = selected.clone();
            let selected_for_rp = selected.clone();

            let row = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(13.0))
                .px(px(16.0))
                .py(px(13.0))
                .when(idx > 0, |d| d.border_t_1().border_color(p.line_2))
                .child(self.badge(meta.glyph, meta.color, 30.0, 12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.fg)
                                        .child(meta.name.clone()),
                                )
                                .when(w.plugin.is_some(), |d| {
                                    d.child(self.pill(self.tr("插件", "Plugin"), p.accent_soft, p.accent))
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(12.0))
                                .child(self.dot(dot_color))
                                .child(div().text_color(status_fg).child(status_text))
                                .child(div().text_color(p.muted).child(format!("· {desc}"))),
                        ),
                )
                .when(is_drifted, |d| {
                    d.child(
                        Button::new(SharedString::from(format!("repair-{}", w.agent)))
                            .label(self.tr("修复", "Repair"))
                            .small()
                            .outline()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let gw = this.wire_gw_input.read(cx).value().to_string();
                                let gw_opt = if gw.trim().is_empty() { None } else { Some(gw.trim().to_string()) };
                                let m_opt = if selected_for_rp.is_empty() { None } else { Some(selected_for_rp.clone()) };
                                let ag = agent_id_rp.clone();
                                this.run_action(
                                    format!("已修复 {ag}"),
                                    move |c| Box::pin(async move { c.connect_wiring(&ag, gw_opt, m_opt).await }),
                                    cx,
                                );
                            })),
                    )
                })
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(p.muted)
                        .child(format!("{} {} ›", self.tr("模型", "Models"), models_count)),
                )
                // Model picker pill button
                .child(
                    div()
                        .id(SharedString::from(format!("pick-{}", w.agent)))
                        .w(px(210.0))
                        .h(px(32.0))
                        .px(px(10.0))
                        .rounded(px(8.0))
                        .bg(p.pill)
                        .border_1()
                        .border_color(if picker_open { p.accent } else { p.line })
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.agent_picker_open.as_deref() == Some(agent_id_pk.as_str()) {
                                this.agent_picker_open = None;
                            } else {
                                this.agent_picker_open = Some(agent_id_pk.clone());
                            }
                            cx.notify();
                        }))
                        .child(self.badge(pill_glyph, pill_color, 17.0, 9.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.5))
                                .text_color(if selected.is_empty() { p.muted } else { p.fg })
                                .truncate()
                                .child(pill_label),
                        )
                        .child(div().text_size(px(10.0)).text_color(p.faint).child("▾")),
                )
                // Magpie high-contrast Switch
                .child(
                    Switch::new(SharedString::from(format!("sw-{}", w.agent)))
                        .checked(is_on)
                        .color(p.switch_on)
                        .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                            let ag = agent_id_sw.clone();
                            if *checked {
                                let gw = this.wire_gw_input.read(cx).value().to_string();
                                let gw_opt = if gw.trim().is_empty() { None } else { Some(gw.trim().to_string()) };
                                let m_opt = if selected_for_sw.is_empty() { None } else { Some(selected_for_sw.clone()) };
                                this.run_action(
                                    format!("已接入 {ag}"),
                                    move |c| Box::pin(async move { c.connect_wiring(&ag, gw_opt, m_opt).await }),
                                    cx,
                                );
                            } else {
                                this.run_action(
                                    format!("已断开 {ag}"),
                                    move |c| Box::pin(async move { c.disconnect_wiring(&ag).await }),
                                    cx,
                                );
                            }
                        })),
                );

            list = list.child(row);

            // Inline searchable grouped model picker drawer when open
            if picker_open {
                let agent_for_opt = w.agent.clone();
                let mut drawer = div()
                    .bg(p.card_2)
                    .border_t_1()
                    .border_color(p.line_2)
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(Input::new(&self.picker_search_input).small());

                // Default option
                if search_q.is_empty() {
                    let ag_def = agent_for_opt.clone();
                    drawer = drawer.child(
                        div()
                            .id(SharedString::from(format!("opt-def-{ag_def}")))
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(7.0))
                            .cursor_pointer()
                            .when(selected.is_empty(), |d| d.bg(p.accent_soft))
                            .hover(|d| d.bg(p.pill))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.agent_draft_models.insert(ag_def.clone(), String::new());
                                this.agent_picker_open = None;
                                if is_on {
                                    let gw = this.wire_gw_input.read(cx).value().to_string();
                                    let gw_opt = if gw.trim().is_empty() { None } else { Some(gw.trim().to_string()) };
                                    let ag = ag_def.clone();
                                    this.run_action(
                                        format!("已恢复 {ag} 默认模型"),
                                        move |c| Box::pin(async move { c.connect_wiring(&ag, gw_opt, None).await }),
                                        cx,
                                    );
                                }
                                cx.notify();
                            }))
                            .child(self.badge("—", 0x52525b, 18.0, 9.0))
                            .child(div().text_size(px(12.5)).text_color(p.fg).child(self.tr("默认（使用 Agent 自带默认模型）", "Default (agent built-in)"))),
                    );
                }

                // Routing groups
                let matched_groups: Vec<&GroupItem> = groups
                    .iter()
                    .filter(|g| search_q.is_empty() || g.id.to_lowercase().contains(&search_q) || format!("group/{}", g.id).to_lowercase().contains(&search_q))
                    .collect();
                if !matched_groups.is_empty() {
                    drawer = drawer.child(
                        div()
                            .px(px(6.0))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.faint)
                            .child(self.tr("路由组", "ROUTING GROUPS")),
                    );
                    for g in matched_groups {
                        let full = format!("group/{}", g.id);
                        let ag_sel = agent_for_opt.clone();
                        let full_click = full.clone();
                        let first_prov = g.members.first().map(|m| m.provider.as_str()).unwrap_or("group");
                        let pm = lookup_provider_meta(first_prov, "");
                        drawer = drawer.child(
                            div()
                                .id(SharedString::from(format!("opt-g-{}-{}", w.agent, g.id)))
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(7.0))
                                .cursor_pointer()
                                .when(selected == full, |d| d.bg(p.accent_soft))
                                .hover(|d| d.bg(p.pill))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.agent_draft_models.insert(ag_sel.clone(), full_click.clone());
                                    this.agent_picker_open = None;
                                    if is_on {
                                        let gw = this.wire_gw_input.read(cx).value().to_string();
                                        let gw_opt = if gw.trim().is_empty() { None } else { Some(gw.trim().to_string()) };
                                        let ag = ag_sel.clone();
                                        let m_pick = full_click.clone();
                                        this.run_action(
                                            format!("已切换 {ag} -> {m_pick}"),
                                            move |c| Box::pin(async move { c.connect_wiring(&ag, gw_opt, Some(m_pick)).await }),
                                            cx,
                                        );
                                    }
                                    cx.notify();
                                }))
                                .child(self.badge(pm.glyph, pm.color, 18.0, 9.0))
                                .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(p.fg).child(humanize_group(&g.id)))
                                .child(div().text_size(px(11.5)).text_color(p.muted).child(format!("{full} · {}", strategy_label(&g.strategy, self.lang)))),
                        );
                    }
                }

                // Providers & their models
                for prov in providers {
                    let matched_models: Vec<&String> = prov
                        .models
                        .iter()
                        .filter(|m| {
                            search_q.is_empty()
                                || m.to_lowercase().contains(&search_q)
                                || prov.id.to_lowercase().contains(&search_q)
                        })
                        .collect();
                    if matched_models.is_empty() {
                        continue;
                    }
                    let pm = lookup_provider_meta(&prov.id, &prov.base_url);
                    drawer = drawer.child(
                        div()
                            .px(px(6.0))
                            .pt(px(4.0))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.faint)
                            .child(pm.name.to_uppercase()),
                    );
                    for m in matched_models {
                        let full = format!("{}/{}", prov.id, m);
                        let ag_sel = agent_for_opt.clone();
                        let full_click = full.clone();
                        drawer = drawer.child(
                            div()
                                .id(SharedString::from(format!("opt-m-{}-{}", w.agent, full)))
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(7.0))
                                .cursor_pointer()
                                .when(selected == full, |d| d.bg(p.accent_soft))
                                .hover(|d| d.bg(p.pill))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.agent_draft_models.insert(ag_sel.clone(), full_click.clone());
                                    this.agent_picker_open = None;
                                    if is_on {
                                        let gw = this.wire_gw_input.read(cx).value().to_string();
                                        let gw_opt = if gw.trim().is_empty() { None } else { Some(gw.trim().to_string()) };
                                        let ag = ag_sel.clone();
                                        let m_pick = full_click.clone();
                                        this.run_action(
                                            format!("已切换 {ag} -> {m_pick}"),
                                            move |c| Box::pin(async move { c.connect_wiring(&ag, gw_opt, Some(m_pick)).await }),
                                            cx,
                                        );
                                    }
                                    cx.notify();
                                }))
                                .child(self.badge(pm.glyph.clone(), pm.color, 18.0, 9.0))
                                .child(div().text_size(px(12.5)).text_color(p.fg).child(m.clone()))
                                .child(div().text_size(px(11.5)).text_color(p.muted).child(format!("{} · via sparrow", pm.name))),
                        );
                    }
                }

                list = list.child(drawer);
            }
        }

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(div().text_size(px(12.5)).text_color(p.muted).px(px(2.0)).child(lead))
            .child(list)
            // Quick add-agent-via-plugin link + collapsible optional remote gateway override
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                Button::new("add-agent-via-plugin")
                                    .label(self.tr("＋ 通过插件添加 Agent", "＋ Add Agent via plugin"))
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.tab = Tab::Plugins;
                                        this.show_add_plugin = true;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("toggle-remote-override")
                                    .label(format!(
                                        "{} {}",
                                        if self.show_remote_override { "▾" } else { "▸" },
                                        self.tr("自定义网关地址（可选）", "Custom gateway URL (optional)")
                                    ))
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_remote_override = !this.show_remote_override;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(self.show_remote_override, |d| {
                        d.child(div().max_w(px(460.0)).child(Input::new(&self.wire_gw_input).small()))
                    }),
            )
    }

    /* ========================================================================
     * 2. Providers View (List + Inline Editor + Magpie Preset Catalog)
     * ====================================================================== */

    fn render_providers(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p();
        let snap = self.snapshot.as_ref();
        let providers = snap.map(|s| s.providers.as_slice()).unwrap_or(&[]);
        let runtimes = snap.map(|s| s.accounts.as_slice()).unwrap_or(&[]);
        let wiring = snap.map(|s| s.wiring.as_slice()).unwrap_or(&[]);

        if self.show_catalog {
            return self.render_provider_catalog(providers, cx).into_any_element();
        }

        let mut list = self.list_card();
        if providers.is_empty() {
            list = list.child(
                div()
                    .p(px(28.0))
                    .flex()
                    .justify_center()
                    .text_size(px(12.5))
                    .text_color(p.muted)
                    .child(self.tr("还没有配置任何供应商，点击下方「＋ 添加供应商」开始。", "No providers configured yet.")),
            );
        }

        for (idx, prov) in providers.iter().enumerate() {
            let meta = lookup_provider_meta(&prov.id, &prov.base_url);
            let is_open = self.expanded_provider.as_deref() == Some(prov.id.as_str());
            let prov_rts: Vec<_> = runtimes.iter().filter(|a| a.provider == prov.id).collect();
            let cooling = prov_rts.iter().find(|a| a.status == "cooldown");

            let (dot_col, health_txt, health_fg) = if !prov.enabled {
                (p.red, self.tr("已禁用", "Disabled").to_string(), p.red)
            } else if let Some(c) = cooling {
                (p.amber, format!("{} {}s", self.tr("冷却中", "Cooldown"), c.cooldown_remaining_secs), p.amber)
            } else if prov.accounts.len() > 1 {
                let ready = prov_rts.iter().filter(|a| a.status == "ready").count();
                (
                    if ready > 0 { p.green } else { p.amber },
                    format!("{}/{} {}", ready, prov.accounts.len(), self.tr("就绪", "ready")),
                    if ready > 0 { p.green } else { p.amber },
                )
            } else if prov.plugin.is_some() {
                (p.green, self.tr("插件供应商", "Plugin provider").to_string(), p.green)
            } else {
                (p.green, self.tr("就绪", "Ready").to_string(), p.green)
            };

            let used_agents: Vec<_> = wiring
                .iter()
                .filter(|w| w.state == "connected" && w.model.as_deref().is_some_and(|m| m.starts_with(&format!("{}/", prov.id))))
                .collect();

            let prov_clone = prov.clone();
            let row = div()
                .id(SharedString::from(format!("prov-row-{}", prov.id)))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(13.0))
                .px(px(16.0))
                .py(px(13.0))
                .cursor_pointer()
                .when(idx > 0, |d| d.border_t_1().border_color(p.line_2))
                .hover(|d| d.bg(p.card_2))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.expanded_provider.as_deref() == Some(prov_clone.id.as_str()) {
                        this.expanded_provider = None;
                        this.edit_prov_draft = None;
                    } else {
                        this.expanded_provider = Some(prov_clone.id.clone());
                        this.edit_prov_proto_idx = PROTOCOLS.iter().position(|x| *x == prov_clone.protocol).unwrap_or(0);
                        this.edit_prov_strat_idx = BUILTIN_STRATEGIES.iter().position(|x| *x == prov_clone.account_strategy).unwrap_or(0);
                        let base_url = prov_clone.base_url.clone();
                        this.edit_prov_base_url_input.update(cx, |st, cx| {
                            st.set_value(base_url, window, cx);
                        });
                        this.edit_prov_draft = Some(prov_clone.clone());
                        this.provider_test_result = None;
                    }
                    cx.notify();
                }))
                .child(self.badge(meta.glyph, meta.color, 30.0, 12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.fg)
                                        .child(meta.name),
                                )
                                .when(prov.plugin.is_some(), |d| d.child(self.pill("插件", p.accent_soft, p.accent))),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(p.muted)
                                .child(format!("{} · {} {}", meta.host, prov.models.len(), self.tr("模型", "models"))),
                        ),
                )
                .when(!used_agents.is_empty(), |d| {
                    d.child(
                        div().flex().flex_row().gap(px(4.0)).children(used_agents.into_iter().map(|w| {
                            let am = agent_meta(&w.agent);
                            self.badge(am.glyph, am.color, 20.0, 9.0)
                        })),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(12.0))
                        .text_color(health_fg)
                        .child(self.dot(dot_col))
                        .child(health_txt),
                )
                .child(div().text_size(px(14.0)).text_color(p.faint).child(if is_open { "⌄" } else { "›" }));

            list = list.child(row);

            if is_open && let Some(draft) = self.edit_prov_draft.clone() {
                list = list.child(self.render_provider_editor(draft, runtimes, cx));
            }
        }

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(list)
            .child(
                div().child(
                    Button::new("btn-open-catalog")
                        .label(self.tr("＋ 添加供应商", "＋ Add provider"))
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_catalog = true;
                            this.picked_preset = None;
                            cx.notify();
                        })),
                ),
            )
            .into_any_element()
    }

    fn render_provider_editor(
        &self,
        draft: ProviderItem,
        runtimes: &[crate::client::AccountRuntimeItem],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.p();
        let pid_del = draft.id.clone();
        let pid_save = draft.id.clone();
        let first_model = draft.models.first().cloned().unwrap_or_default();
        let pid_test = draft.id.clone();

        div()
            .bg(p.card_2)
            .border_t_1()
            .border_color(p.line_2)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            // Protocol + Strategy + Base URL
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(10.0))
                    .items_center()
                    .child(
                        Button::new("edit-prov-proto")
                            .label(format!("{}: {}", self.tr("协议", "Protocol"), protocol_label(PROTOCOLS[self.edit_prov_proto_idx])))
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.edit_prov_proto_idx = (this.edit_prov_proto_idx + 1) % PROTOCOLS.len();
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("edit-prov-strat")
                            .label(format!(
                                "{}: {}",
                                self.tr("账号策略", "Strategy"),
                                strategy_label(BUILTIN_STRATEGIES[self.edit_prov_strat_idx], self.lang)
                            ))
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.edit_prov_strat_idx = (this.edit_prov_strat_idx + 1) % BUILTIN_STRATEGIES.len();
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1().min_w(px(220.0)).child(Input::new(&self.edit_prov_base_url_input).small())),
            )
            // Models chips
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().text_size(px(11.5)).text_color(p.muted).child(self.tr("模型列表", "Models")))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap(px(6.0))
                            .children(draft.models.iter().map(|m| {
                                let m_rm = m.clone();
                                div()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(6.0))
                                    .bg(p.pill)
                                    .border_1()
                                    .border_color(p.line)
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .text_size(px(11.5))
                                    .text_color(p.fg_2)
                                    .child(m.clone())
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("rm-mod-{m_rm}")))
                                            .cursor_pointer()
                                            .text_color(p.faint)
                                            .hover(|d| d.text_color(p.red))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(d) = &mut this.edit_prov_draft {
                                                    d.models.retain(|x| x != &m_rm);
                                                    cx.notify();
                                                }
                                            }))
                                            .child("×"),
                                    )
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .max_w(px(360.0))
                            .child(div().flex_1().child(Input::new(&self.edit_prov_model_input).small()))
                            .child(
                                Button::new("edit-prov-add-model")
                                    .label(self.tr("添加", "Add"))
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let m = this.edit_prov_model_input.read(cx).value().to_string().trim().to_string();
                                        if !m.is_empty()
                                            && let Some(d) = &mut this.edit_prov_draft
                                            && !d.models.contains(&m)
                                        {
                                            d.models.push(m);
                                            this.edit_prov_model_input.update(cx, |st, cx| st.set_value("", window, cx));
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
            // Accounts pool
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().text_size(px(11.5)).text_color(p.muted).child(self.tr("账号池", "Accounts")))
                    .children(draft.accounts.iter().enumerate().map(|(ai, acc)| {
                        let rt = runtimes.iter().find(|r| r.provider == draft.id && r.account == acc.id);
                        let is_cool = rt.is_some_and(|r| r.status == "cooldown");
                        let prov_rs = draft.id.clone();
                        let acc_rs = acc.id.clone();
                        let acc_len = draft.accounts.len();
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(8.0))
                            .bg(p.card)
                            .border_1()
                            .border_color(p.line_2)
                            .child(self.dot(if is_cool { p.amber } else { p.green }))
                            .child(div().w(px(90.0)).text_size(px(12.0)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child(acc.id.clone()))
                            .child(div().flex_1().text_size(px(11.5)).text_color(p.muted).child(if acc.api_key.is_empty() {
                                if draft.plugin.is_some() {
                                    self.tr("插件鉴权", "Plugin auth")
                                } else {
                                    self.tr("无需密钥", "No key")
                                }
                            } else {
                                self.tr("已配置密钥", "Key configured")
                            }))
                            .when_some(rt, |d, r| {
                                d.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(p.faint)
                                        .child(format!("{} req / {} err", r.requests, r.failures)),
                                )
                            })
                            .when(is_cool, |d| {
                                d.child(
                                    Button::new(SharedString::from(format!("rs-{prov_rs}-{acc_rs}")))
                                        .label(self.tr("重置冷却", "Reset"))
                                        .small()
                                        .outline()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let pr = prov_rs.clone();
                                            let ac = acc_rs.clone();
                                            this.run_action(
                                                "已重置冷却",
                                                move |c| Box::pin(async move { c.reset_account(&pr, &ac).await }),
                                                cx,
                                            );
                                        })),
                                )
                            })
                            .when(acc_len > 1, |d| {
                                d.child(
                                    Button::new(SharedString::from(format!("rm-acc-{ai}")))
                                        .label("×")
                                        .small()
                                        .ghost()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(d) = &mut this.edit_prov_draft
                                                && ai < d.accounts.len()
                                            {
                                                d.accounts.remove(ai);
                                                cx.notify();
                                            }
                                        })),
                                )
                            })
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .child(div().w(px(130.0)).child(Input::new(&self.edit_prov_acc_id_input).small()))
                            .child(div().flex_1().child(Input::new(&self.edit_prov_acc_key_input).small()))
                            .child(
                                Button::new("edit-prov-add-acc")
                                    .label(self.tr("＋ 添加账号", "＋ Add account"))
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let key = this.edit_prov_acc_key_input.read(cx).value().to_string().trim().to_string();
                                        let raw_id = this.edit_prov_acc_id_input.read(cx).value().to_string().trim().to_string();
                                        if let Some(d) = &mut this.edit_prov_draft {
                                            let id = if raw_id.is_empty() { format!("acct-{}", d.accounts.len() + 1) } else { raw_id };
                                            if !d.accounts.iter().any(|a| a.id == id) {
                                                d.accounts.push(AccountConfigItem { id, api_key: key, weight: 1, enabled: true });
                                                this.edit_prov_acc_id_input.update(cx, |st, cx| st.set_value("", window, cx));
                                                this.edit_prov_acc_key_input.update(cx, |st, cx| st.set_value("", window, cx));
                                                cx.notify();
                                            }
                                        }
                                    })),
                            ),
                    ),
            )
            // Inline test result
            .when_some(self.provider_test_result.as_ref().filter(|(id, _)| id == &draft.id), |d, (_, res)| {
                let (bg, fg, lbl) = if res.ok { (p.green_soft, p.green, "OK") } else { (p.red_soft, p.red, "ERR") };
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(12.0))
                        .child(self.pill(lbl, bg, fg))
                        .child(
                            div().text_color(p.fg_2).child(format!(
                                "{} · {}ms · {}",
                                res.status,
                                res.latency_ms,
                                res.preview.as_deref().or(res.error.as_deref()).unwrap_or("")
                            )),
                        ),
                )
            })
            // Footer actions
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        Button::new("edit-prov-delete")
                            .label(self.tr("删除", "Delete"))
                            .small()
                            .danger()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let id = pid_del.clone();
                                this.expanded_provider = None;
                                this.edit_prov_draft = None;
                                this.run_action(
                                    format!("已删除 {id}"),
                                    move |c| Box::pin(async move { c.delete_provider(&id).await }),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .child(
                                Button::new("edit-prov-test")
                                    .label(self.tr("测试连接", "Test"))
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if first_model.is_empty() {
                                            this.notify("请先添加模型", true, cx);
                                            return;
                                        }
                                        let target = format!("{pid_test}/{first_model}");
                                        let pid_res = pid_test.clone();
                                        let client = this.current_client(cx);
                                        let rt = this.rt.clone();
                                        cx.spawn(async move |this, cx| {
                                            let res = rt
                                                .spawn(async move { client.test_connectivity(&target, "Reply with ok.").await })
                                                .await
                                                .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
                                            let _ = this.update(cx, |app, cx| {
                                                match res {
                                                    Ok(tr) => app.provider_test_result = Some((pid_res, tr)),
                                                    Err(e) => app.notify(format!("{e}"), true, cx),
                                                }
                                                cx.notify();
                                            });
                                        })
                                        .detach();
                                    })),
                            )
                            .child(
                                Button::new("edit-prov-save")
                                    .label(self.tr("保存", "Save"))
                                    .small()
                                    .primary()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(mut d) = this.edit_prov_draft.clone() {
                                            d.protocol = PROTOCOLS[this.edit_prov_proto_idx].to_string();
                                            d.account_strategy = BUILTIN_STRATEGIES[this.edit_prov_strat_idx].to_string();
                                            d.base_url = this.edit_prov_base_url_input.read(cx).value().to_string().trim().to_string();
                                            let id = pid_save.clone();
                                            this.run_action(
                                                format!("已保存 {id}"),
                                                move |c| Box::pin(async move { c.update_provider(&id, &d).await }),
                                                cx,
                                            );
                                        }
                                    })),
                            ),
                    ),
            )
    }

    fn render_provider_catalog(&self, existing: &[ProviderItem], cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p();
        if let Some(preset) = self.picked_preset {
            return div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .p(px(18.0))
                .bg(p.card)
                .border_1()
                .border_color(p.line)
                .rounded(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(self.badge(preset.glyph, preset.color, 30.0, 12.0))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(14.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.fg)
                                .child(preset.name),
                        )
                        .child(
                            Button::new("preset-back")
                                .label(self.tr("← 返回", "← Back"))
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.picked_preset = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("preset-close")
                                .label(self.tr("关闭", "Close"))
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.picked_preset = None;
                                    this.show_catalog = false;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(div().text_size(px(11.5)).text_color(p.muted).child(self.tr("供应商 ID", "Provider ID")))
                                .child(Input::new(&self.add_prov_id_input).small()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(div().text_size(px(11.5)).text_color(p.muted).child(self.tr("协议类型", "Protocol")))
                                .child(
                                    Button::new("add-prov-proto")
                                        .label(protocol_label(PROTOCOLS[self.add_prov_proto_idx]))
                                        .small()
                                        .outline()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.add_prov_proto_idx = (this.add_prov_proto_idx + 1) % PROTOCOLS.len();
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(div().text_size(px(11.5)).text_color(p.muted).child(self.tr("接口地址 (Base URL)", "Base URL")))
                        .child(Input::new(&self.add_prov_url_input).small()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(div().text_size(px(11.5)).text_color(p.muted).child(if preset.requires_key {
                            "API Key"
                        } else {
                            self.tr("API Key（本机服务通常可留空）", "API Key (optional for local)")
                        }))
                        .child(Input::new(&self.add_prov_key_input).small()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(div().text_size(px(11.5)).text_color(p.muted).child(self.tr("模型列表（已预填常用模型）", "Models")))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .gap(px(6.0))
                                .children(self.add_prov_models.iter().map(|m| {
                                    let m_rm = m.clone();
                                    div()
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .bg(p.pill)
                                        .border_1()
                                        .border_color(p.line)
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .text_size(px(11.5))
                                        .text_color(p.fg_2)
                                        .child(m.clone())
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("add-rm-m-{m_rm}")))
                                                .cursor_pointer()
                                                .text_color(p.faint)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.add_prov_models.retain(|x| x != &m_rm);
                                                    cx.notify();
                                                }))
                                                .child("×"),
                                        )
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(8.0))
                                .child(div().flex_1().child(Input::new(&self.add_prov_model_input).small()))
                                .child(
                                    Button::new("add-preset-add-model")
                                        .label(self.tr("添加模型", "Add model"))
                                        .small()
                                        .outline()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let m = this.add_prov_model_input.read(cx).value().to_string().trim().to_string();
                                            if !m.is_empty() && !this.add_prov_models.contains(&m) {
                                                this.add_prov_models.push(m);
                                                this.add_prov_model_input.update(cx, |st, cx| st.set_value("", window, cx));
                                                cx.notify();
                                            }
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            Button::new("add-preset-cancel")
                                .label(self.tr("取消", "Cancel"))
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.picked_preset = None;
                                    this.show_catalog = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("add-preset-submit")
                                .label(self.tr("添加供应商", "Add provider"))
                                .small()
                                .primary()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let id = this.add_prov_id_input.read(cx).value().to_string().trim().to_string();
                                    let url = this.add_prov_url_input.read(cx).value().to_string().trim().to_string();
                                    let key = this.add_prov_key_input.read(cx).value().to_string().trim().to_string();
                                    let proto = PROTOCOLS[this.add_prov_proto_idx].to_string();
                                    let models = this.add_prov_models.clone();
                                    if id.is_empty() {
                                        this.notify("请输入供应商 ID", true, cx);
                                        return;
                                    }
                                    this.picked_preset = None;
                                    this.show_catalog = false;
                                    this.run_action(
                                        format!("已添加 {id}"),
                                        move |c| {
                                            Box::pin(async move {
                                                c.create_provider(&id, &proto, &url, models, &key, "order").await
                                            })
                                        },
                                        cx,
                                    );
                                })),
                        ),
                )
                .into_any_element();
        }

        let configured: HashSet<String> = existing.iter().map(|e| e.id.to_lowercase()).collect();
        let q = self.catalog_search_input.read(cx).value().to_string().trim().to_lowercase();

        let categories = [
            (PresetCategory::Provider, self.tr("供应商", "Providers")),
            (PresetCategory::Relay, self.tr("中转 · 一个密钥背后多家供应商", "Relays · one key for many providers")),
            (PresetCategory::Local, self.tr("本机 / 自定义", "Local / Custom")),
        ];

        let mut root = div().flex().flex_col().gap(px(16.0)).child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.fg)
                        .child(self.tr("添加供应商", "Add provider")),
                )
                .child(div().w(px(220.0)).child(Input::new(&self.catalog_search_input).small()))
                .child(
                    Button::new("catalog-close")
                        .label(self.tr("关闭", "Close"))
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_catalog = false;
                            cx.notify();
                        })),
                ),
        );

        for (cat, label) in categories {
            let items: Vec<&'static ProviderPreset> = PRESETS
                .iter()
                .filter(|pr| {
                    pr.category == cat
                        && (q.is_empty()
                            || pr.name.to_lowercase().contains(&q)
                            || pr.id.to_lowercase().contains(&q)
                            || pr.host.to_lowercase().contains(&q))
                })
                .collect();
            if items.is_empty() {
                continue;
            }
            let mut section = div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(div().text_size(px(11.5)).text_color(p.muted).px(px(2.0)).child(label));

            for chunk in items.chunks(4) {
                let mut row = div().flex().flex_row().gap(px(8.0));
                for &pr in chunk {
                    let exists = pr.id != "custom" && configured.contains(pr.id);
                    let sub = match self.lang {
                        Lang::Zh => pr.note_zh.unwrap_or(pr.host),
                        Lang::En => pr.note_en.unwrap_or(pr.host),
                    };
                    row = row.child(
                        div()
                            .id(SharedString::from(format!("preset-{}", pr.id)))
                            .flex_1()
                            .min_w_0()
                            .p(px(11.0))
                            .rounded(px(10.0))
                            .bg(p.card)
                            .border_1()
                            .border_color(p.line)
                            .cursor_pointer()
                            .hover(|d| d.bg(p.pill))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.picked_preset = Some(pr);
                                this.add_prov_proto_idx = PROTOCOLS.iter().position(|x| *x == pr.protocol).unwrap_or(0);
                                this.add_prov_models = pr.default_models.iter().map(|s| (*s).to_string()).collect();
                                let default_id = if pr.id == "custom" { "" } else { pr.id };
                                this.add_prov_id_input.update(cx, |st, cx| st.set_value(default_id, window, cx));
                                this.add_prov_url_input.update(cx, |st, cx| st.set_value(pr.base_url, window, cx));
                                this.add_prov_key_input.update(cx, |st, cx| st.set_value("", window, cx));
                                cx.notify();
                            }))
                            .child(self.badge(pr.glyph, pr.color, 28.0, 11.5))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.fg)
                                            .truncate()
                                            .child(pr.name),
                                    )
                                    .child(div().text_size(px(11.0)).text_color(p.faint).truncate().child(sub)),
                            )
                            .when(exists, |d| d.child(div().text_color(p.green).text_size(px(13.0)).child("✓"))),
                    );
                }
                // Fill trailing empty slots to keep uniform 4-column width
                for _ in chunk.len()..4 {
                    row = row.child(div().flex_1());
                }
                section = section.child(row);
            }
            root = root.child(section);
        }

        root.into_any_element()
    }

    /* ========================================================================
     * 3. Routing View (Live 3-column flow + Group Builder)
     * ====================================================================== */

    fn render_routing(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p();
        let snap = self.snapshot.as_ref();
        let groups = snap.map(|s| s.groups.as_slice()).unwrap_or(&[]);
        let providers = snap.map(|s| s.providers.as_slice()).unwrap_or(&[]);
        let runtimes = snap.map(|s| s.accounts.as_slice()).unwrap_or(&[]);
        let wiring = snap.map(|s| s.wiring.as_slice()).unwrap_or(&[]);
        let active_group = self.active_group_id.as_deref().and_then(|gid| groups.iter().find(|g| g.id == gid));
        let connected_agents: Vec<_> = wiring.iter().filter(|w| w.state == "connected").collect();
        let failovers: usize = self.events.iter().map(|e| e.failed_before.len()).sum();
        let last_event = self.events.first();

        let mut root = div().flex().flex_col().gap(px(14.0)).child(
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
                        .gap(px(8.0))
                        .text_size(px(12.5))
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child(self.tr("路由", "Routing")))
                        .child(self.dot(p.green))
                        .child(div().text_color(p.muted).child(self.tr("实时 · 网关正在做的决定", "Live · decisions the gateway is making"))),
                )
                .when(groups.len() > 1, |d| {
                    d.child(div().flex().flex_row().gap(px(6.0)).children(groups.iter().map(|g| {
                        let gid = g.id.clone();
                        let active = self.active_group_id.as_deref() == Some(g.id.as_str());
                        let btn = Button::new(SharedString::from(format!("rt-sel-{}", g.id)))
                            .label(humanize_group(&g.id))
                            .small()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active_group_id = Some(gid.clone());
                                this.sync_active_group_route(cx);
                                cx.notify();
                            }));
                        if active { btn.primary() } else { btn.ghost() }
                    })))
                }),
        );

        // Live 3-column flow card
        if let Some(grp) = active_group {
            let candidates: Vec<(String, String, String)> = if !self.route_candidates.is_empty() {
                self.route_candidates
                    .iter()
                    .take(6)
                    .map(|c| (c.provider.clone(), c.account.clone(), c.model.clone()))
                    .collect()
            } else {
                grp.members
                    .iter()
                    .take(6)
                    .map(|m| (m.provider.clone(), "main".into(), m.model.clone()))
                    .collect()
            };

            let listen = snap.map(|s| s.status.listen.as_str()).unwrap_or("127.0.0.1:8787");
            let total_reqs = snap.map(|s| s.status.requests_total).unwrap_or(0);
            let first_label = candidates
                .first()
                .map(|(pr, _, m)| format!("{} {} · {m}", lookup_provider_meta(pr, "").name, self.tr("排第一", "first choice")))
                .unwrap_or_else(|| self.tr("还没有成员", "No members yet").into());

            let flow_card = div()
                .bg(p.card)
                .border_1()
                .border_color(p.line)
                .rounded(px(12.0))
                .p(px(18.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child(humanize_group(&grp.id)))
                        .child(div().text_size(px(12.0)).text_color(p.muted).child(format!("group/{}", grp.id)))
                        .child(self.pill(strategy_label(&grp.strategy, self.lang), p.pill, p.fg_2)),
                )
                .child(div().text_size(px(12.5)).text_color(p.fg_2).child(strategy_desc(&grp.strategy, self.lang)))
                // 3-column flow
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(18.0))
                        .py(px(6.0))
                        // Left: Connected Agents
                        .child(
                            div().w(px(180.0)).flex().flex_col().gap(px(8.0)).children(
                                if connected_agents.is_empty() {
                                    vec![div()
                                        .p(px(10.0))
                                        .rounded(px(9.0))
                                        .bg(p.card_2)
                                        .border_1()
                                        .border_color(p.line)
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .text_size(px(12.0))
                                        .text_color(p.muted)
                                        .child(self.tr("未接入 Agent", "No connected agents"))]
                                } else {
                                    connected_agents
                                        .iter()
                                        .map(|w| {
                                            let am = agent_meta(&w.agent);
                                            div()
                                                .p(px(10.0))
                                                .rounded(px(9.0))
                                                .bg(p.card_2)
                                                .border_1()
                                                .border_color(p.line)
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .gap(px(3.0))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(6.0))
                                                        .child(self.badge(am.glyph, am.color, 18.0, 9.0))
                                                        .child(div().text_size(px(12.0)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child(am.name)),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .text_color(p.muted)
                                                        .truncate()
                                                        .child(w.model.clone().unwrap_or_else(|| "default".into())),
                                                )
                                        })
                                        .collect()
                                },
                            ),
                        )
                        .child(div().text_color(p.faint).text_size(px(16.0)).child("⇢"))
                        // Center: Sparrow Hub
                        .child(
                            div()
                                .w(px(140.0))
                                .p(px(14.0))
                                .rounded(px(12.0))
                                .bg(p.card_2)
                                .border_1()
                                .border_color(p.line)
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(4.0))
                                .child(div().text_size(px(13.5)).font_weight(FontWeight::BOLD).text_color(p.fg).child("sparrow"))
                                .child(div().text_size(px(10.5)).text_color(p.muted).child(listen.to_string()))
                                .child(self.pill(strategy_label(&grp.strategy, self.lang), p.pill, p.fg_2)),
                        )
                        .child(div().text_color(p.faint).text_size(px(16.0)).child("⇢"))
                        // Right: Candidate order
                        .child(
                            div().flex_1().flex().flex_col().gap(px(7.0)).children(candidates.iter().enumerate().map(|(ci, (pr, ac, m))| {
                                let prov_cfg = providers.iter().find(|x| &x.id == pr);
                                let meta = lookup_provider_meta(pr, prov_cfg.map(|x| x.base_url.as_str()).unwrap_or(""));
                                let rt = runtimes.iter().find(|r| &r.provider == pr && &r.account == ac);
                                let is_cool = rt.is_some_and(|r| r.status == "cooldown");
                                let is_last_hit = last_event.is_some_and(|e| &e.provider == pr && &e.upstream_model == m);
                                let keys = prov_cfg.map(|x| x.accounts.len()).unwrap_or(1);

                                let right_txt = if let Some(r) = rt.filter(|r| r.status == "cooldown") {
                                    format!("{} {}s", self.tr("限流 ·", "Cooldown"), r.cooldown_remaining_secs)
                                } else if is_last_hit {
                                    self.tr("最近响应", "Last hit").to_string()
                                } else {
                                    format!("{keys} {}", self.tr("个 Key", "keys"))
                                };

                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(9.0))
                                    .px(px(12.0))
                                    .py(px(8.0))
                                    .rounded(px(9.0))
                                    .bg(p.card_2)
                                    .border_1()
                                    .border_color(if ci == 0 { p.fg_2 } else { p.line })
                                    .child(self.dot(if is_cool { p.amber } else if ci == 0 { p.green } else { p.faint }))
                                    .child(self.badge(meta.glyph, meta.color, 20.0, 9.5))
                                    .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child(meta.name))
                                    .child(div().flex_1().min_w_0().text_size(px(11.5)).text_color(p.muted).truncate().child(m.clone()))
                                    .child(div().text_size(px(11.5)).text_color(if is_cool { p.red } else { p.faint }).child(right_txt))
                            })),
                        ),
                )
                // Summary bar
                .child(
                    div()
                        .pt(px(10.0))
                        .border_t_1()
                        .border_color(p.line_2)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(p.fg).child(first_label))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(22.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .items_end()
                                        .child(div().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child(format!("{total_reqs}")))
                                        .child(div().text_size(px(11.0)).text_color(p.muted).child(self.tr("请求", "Requests"))),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .items_end()
                                        .child(div().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child(format!("{failovers}")))
                                        .child(div().text_size(px(11.0)).text_color(p.muted).child(self.tr("改道", "Failovers"))),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .items_end()
                                        .child(
                                            div()
                                                .text_size(px(16.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.fg)
                                                .child(last_event.map(|e| format!("{}ms", e.ms)).unwrap_or_else(|| "—".into())),
                                        )
                                        .child(div().text_size(px(11.0)).text_color(p.muted).child(self.tr("最近延迟", "Last latency"))),
                                ),
                        ),
                )
                // Recent routing trace
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.fg_2)
                                .child(self.tr("最近一个请求是怎么路由的", "How the latest request was routed")),
                        )
                        .when(self.events.is_empty(), |d| {
                            d.child(div().text_size(px(12.0)).text_color(p.muted).child(self.tr("还没有请求记录。", "No requests yet.")))
                        })
                        .children(self.events.iter().take(4).enumerate().map(|(i, ev)| {
                            let fb = if ev.failed_before.is_empty() {
                                String::new()
                            } else {
                                format!(" · 改道自 {}", ev.failed_before.join(", "))
                            };
                            div()
                                .text_size(px(12.0))
                                .text_color(if i == 0 { p.fg } else { p.muted })
                                .child(format!("• {} → {}/{}@{} ({} · {}ms{fb})", ev.model, ev.provider, ev.upstream_model, ev.account, ev.status, ev.ms))
                        })),
                );

            root = root.child(flow_card);
        }

        // Section bar: Routing groups
        root = root.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .pt(px(6.0))
                .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg_2).child(self.tr("路由组", "Routing groups")))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().text_size(px(12.0)).text_color(p.muted).child(self.tr("Agent 当作一个模型来选", "Agents pick one as a single model")))
                        .child(
                            Button::new("btn-new-group")
                                .label(self.tr("新建组", "New group"))
                                .small()
                                .primary()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.editing_group_is_new = true;
                                    this.show_group_builder = true;
                                    this.grp_edit_strat = "order".into();
                                    this.grp_edit_members.clear();
                                    this.grp_edit_id_input.update(cx, |st, cx| st.set_value("", window, cx));
                                    cx.notify();
                                })),
                        ),
                ),
        );

        // Group builder card
        if self.show_group_builder {
            root = root.child(self.render_group_builder(providers, cx));
        }

        // Groups list
        let mut grp_list = self.list_card();
        if groups.is_empty() {
            grp_list = grp_list.child(
                div()
                    .p(px(24.0))
                    .flex()
                    .justify_center()
                    .text_size(px(12.5))
                    .text_color(p.muted)
                    .child(self.tr("还没有路由组，点击右上角「新建组」开始。", "No routing groups yet.")),
            );
        }
        for (idx, g) in groups.iter().enumerate() {
            let g_edit = g.clone();
            let gid_del = g.id.clone();
            let chain = g
                .members
                .iter()
                .map(|m| {
                    let wt = if m.weight > 1 { format!(" ×{}", m.weight) } else { String::new() };
                    format!("{} · {}{wt}", lookup_provider_meta(&m.provider, "").name, m.model)
                })
                .collect::<Vec<_>>()
                .join(" → ");
            let stack_items: Vec<_> = g.members.iter().take(3).collect();

            grp_list = grp_list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(13.0))
                    .px(px(16.0))
                    .py(px(13.0))
                    .when(idx > 0, |d| d.border_t_1().border_color(p.line_2))
                    .child(
                        div().flex().flex_row().items_center().gap(px(2.0)).children(stack_items.into_iter().map(|m| {
                            let pm = lookup_provider_meta(&m.provider, "");
                            self.badge(pm.glyph, pm.color, 20.0, 9.0)
                        })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child(humanize_group(&g.id)))
                                    .child(div().text_size(px(11.5)).text_color(p.faint).child(format!("group/{}", g.id))),
                            )
                            .child(div().text_size(px(12.0)).text_color(p.muted).truncate().child(chain)),
                    )
                    .child(self.pill(strategy_label(&g.strategy, self.lang), p.pill, p.fg_2))
                    .child(
                        Button::new(SharedString::from(format!("edit-grp-{}", g.id)))
                            .label(self.tr("编辑", "Edit"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.editing_group_is_new = false;
                                this.show_group_builder = true;
                                this.grp_edit_strat = g_edit.strategy.clone();
                                this.grp_edit_members = g_edit.members.clone();
                                let id = g_edit.id.clone();
                                this.grp_edit_id_input.update(cx, |st, cx| st.set_value(id, window, cx));
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("del-grp-{}", g.id)))
                            .label(self.tr("删除", "Delete"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let id = gid_del.clone();
                                this.run_action(
                                    format!("已删除 {id}"),
                                    move |c| Box::pin(async move { c.delete_group(&id).await }),
                                    cx,
                                );
                            })),
                    ),
            );
        }

        root.child(grp_list)
    }

    fn render_group_builder(&self, providers: &[ProviderItem], cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p();
        let all_strats = self.all_strategies();
        let is_new = self.editing_group_is_new;

        div()
            .bg(p.card)
            .border_1()
            .border_color(p.line)
            .rounded(px(12.0))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.fg)
                            .child(if is_new { self.tr("新建路由组", "New routing group") } else { self.tr("编辑路由组", "Edit routing group") }),
                    )
                    .child(
                        Button::new("grp-builder-close")
                            .label(self.tr("关闭", "Close"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_group_builder = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.0))
                    .items_center()
                    .child(div().w(px(220.0)).child(Input::new(&self.grp_edit_id_input).small()))
                    .child(
                        Button::new("grp-builder-strat")
                            .label(format!("{}: {}", self.tr("策略", "Strategy"), strategy_label(&self.grp_edit_strat, self.lang)))
                            .small()
                            .outline()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let idx = all_strats.iter().position(|s| s == &this.grp_edit_strat).unwrap_or(0);
                                let next = (idx + 1) % all_strats.len().max(1);
                                if let Some(s) = all_strats.get(next) {
                                    this.grp_edit_strat = s.clone();
                                }
                                cx.notify();
                            })),
                    ),
            )
            // Selected members
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().text_size(px(11.5)).text_color(p.muted).child(self.tr("候选成员", "Members")))
                    .when(self.grp_edit_members.is_empty(), |d| {
                        d.child(div().text_size(px(12.0)).text_color(p.faint).child(self.tr("点击下方模型快速加入。", "Click a model below to add.")))
                    })
                    .children(self.grp_edit_members.iter().enumerate().map(|(mi, m)| {
                        let pm = lookup_provider_meta(&m.provider, "");
                        let total = self.grp_edit_members.len();
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(8.0))
                            .bg(p.card_2)
                            .border_1()
                            .border_color(p.line_2)
                            .child(self.badge(pm.glyph, pm.color, 18.0, 9.0))
                            .child(div().flex_1().text_size(px(12.0)).text_color(p.fg).child(format!("{}/{}", m.provider, m.model)))
                            .child(div().text_size(px(11.5)).text_color(p.muted).child(format!("×{}", m.weight)))
                            .child(
                                Button::new(SharedString::from(format!("gm-minus-{mi}")))
                                    .label("-")
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(item) = this.grp_edit_members.get_mut(mi) {
                                            item.weight = item.weight.saturating_sub(1).max(1);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("gm-plus-{mi}")))
                                    .label("+")
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(item) = this.grp_edit_members.get_mut(mi) {
                                            item.weight = item.weight.saturating_add(1);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .when(mi > 0, |d| {
                                d.child(
                                    Button::new(SharedString::from(format!("gm-up-{mi}")))
                                        .label("↑")
                                        .small()
                                        .ghost()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if mi > 0 && mi < this.grp_edit_members.len() {
                                                this.grp_edit_members.swap(mi, mi - 1);
                                                cx.notify();
                                            }
                                        })),
                                )
                            })
                            .when(mi + 1 < total, |d| {
                                d.child(
                                    Button::new(SharedString::from(format!("gm-dn-{mi}")))
                                        .label("↓")
                                        .small()
                                        .ghost()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if mi + 1 < this.grp_edit_members.len() {
                                                this.grp_edit_members.swap(mi, mi + 1);
                                                cx.notify();
                                            }
                                        })),
                                )
                            })
                            .child(
                                Button::new(SharedString::from(format!("gm-rm-{mi}")))
                                    .label("×")
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if mi < this.grp_edit_members.len() {
                                            this.grp_edit_members.remove(mi);
                                            cx.notify();
                                        }
                                    })),
                            )
                    })),
            )
            // Clickable model chips to append
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().text_size(px(11.5)).text_color(p.muted).child(self.tr("点击下方模型快速加入", "Click a model below to add")))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap(px(6.0))
                            .children(providers.iter().flat_map(|prov| {
                                prov.models.iter().map(|m| {
                                    let pid = prov.id.clone();
                                    let mod_name = m.clone();
                                    Button::new(SharedString::from(format!("pick-mem-{pid}-{mod_name}")))
                                        .label(format!("{pid}/{mod_name}"))
                                        .small()
                                        .outline()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.grp_edit_members.push(GroupMemberItem {
                                                provider: pid.clone(),
                                                model: mod_name.clone(),
                                                weight: 1,
                                            });
                                            cx.notify();
                                        }))
                                })
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        Button::new("grp-builder-cancel")
                            .label(self.tr("取消", "Cancel"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_group_builder = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("grp-builder-save")
                            .label(self.tr("保存", "Save"))
                            .small()
                            .primary()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let id = this.grp_edit_id_input.read(cx).value().to_string().trim().to_string();
                                let strat = this.grp_edit_strat.clone();
                                let members = this.grp_edit_members.clone();
                                if id.is_empty() || members.is_empty() {
                                    this.notify("请输入组 ID 并至少添加一个成员", true, cx);
                                    return;
                                }
                                this.show_group_builder = false;
                                if is_new {
                                    this.run_action(
                                        format!("已创建组 {id}"),
                                        move |c| Box::pin(async move { c.create_group(&id, &strat, members).await }),
                                        cx,
                                    );
                                } else {
                                    let item = GroupItem { id: id.clone(), strategy: strat, enabled: true, members };
                                    this.run_action(
                                        format!("已保存组 {id}"),
                                        move |c| Box::pin(async move { c.update_group(&id, &item).await }),
                                        cx,
                                    );
                                }
                            })),
                    ),
            )
    }

    /* ========================================================================
     * 4. Gateway View
     * ====================================================================== */

    fn render_gateway(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p();
        let snap = self.snapshot.as_ref();
        let listen = snap.map(|s| s.status.listen.as_str()).unwrap_or("127.0.0.1:8787");
        let reqs = snap.map(|s| s.status.requests_total).unwrap_or(0);
        let uptime = snap.map(|s| format_duration(s.status.uptime_secs)).unwrap_or_else(|| "0s".into());
        let base = format!("http://{}", listen.replace("0.0.0.0", "127.0.0.1"));

        let endpoints = [
            ("OpenAI Chat", format!("{base}/v1/chat/completions")),
            ("OpenAI Responses", format!("{base}/v1/responses")),
            ("Anthropic Messages", format!("{base}/v1/messages")),
            ("Google Gemini", format!("{base}/v1beta/models/{{model}}:generateContent")),
        ];

        let kpi = |label: &'static str, val: SharedString| {
            div()
                .flex_1()
                .bg(p.card)
                .border_1()
                .border_color(p.line)
                .rounded(px(11.0))
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(div().text_size(px(11.5)).text_color(p.muted).child(label))
                .child(div().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child(val))
        };

        let mut ep_list = self.list_card();
        for (i, (name, url)) in endpoints.into_iter().enumerate() {
            let url_copy = url.clone();
            ep_list = ep_list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(16.0))
                    .py(px(10.0))
                    .when(i > 0, |d| d.border_t_1().border_color(p.line_2))
                    .child(div().w(px(140.0)).text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(p.fg).child(name))
                    .child(div().flex_1().text_size(px(12.0)).text_color(p.muted).truncate().child(url))
                    .child(
                        Button::new(SharedString::from(format!("copy-ep-{i}")))
                            .label(self.tr("复制", "Copy"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(url_copy.clone()));
                                this.notify("已复制到剪贴板", false, cx);
                            })),
                    ),
            );
        }

        let mut log_list = self.list_card();
        if self.events.is_empty() {
            log_list = log_list.child(
                div()
                    .p(px(22.0))
                    .flex()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(p.muted)
                    .child(self.tr("等待网关请求…", "Waiting for requests…")),
            );
        } else {
            for (i, ev) in self.events.iter().take(25).enumerate() {
                let (bg, fg) = if ev.status < 400 { (p.green_soft, p.green) } else { (p.red_soft, p.red) };
                log_list = log_list.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .px(px(16.0))
                        .py(px(9.0))
                        .when(i > 0, |d| d.border_t_1().border_color(p.line_2))
                        .text_size(px(12.0))
                        .child(self.pill(format!("{}", ev.status), bg, fg))
                        .child(div().w(px(180.0)).text_color(p.fg).truncate().child(ev.model.clone()))
                        .child(div().flex_1().text_color(p.muted).truncate().child(format!("{}/{}@{}", ev.provider, ev.upstream_model, ev.account)))
                        .child(div().text_color(p.faint).child(format!("{}ms", ev.ms))),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.0))
                    .child(kpi(self.tr("网关状态", "Status"), self.attached_label.clone().into()))
                    .child(kpi(self.tr("监听地址", "Listen"), listen.to_string().into()))
                    .child(kpi(self.tr("总请求", "Requests"), format!("{reqs}").into()))
                    .child(kpi(self.tr("运行时长", "Uptime"), uptime.into())),
            )
            .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg_2).child(self.tr("协议端点", "Endpoints")))
            .child(ep_list)
            .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg_2).child(self.tr("连通性测试", "Connectivity tester")))
            .child(
                div()
                    .bg(p.card)
                    .border_1()
                    .border_color(p.line)
                    .rounded(px(12.0))
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .child(div().w(px(230.0)).child(Input::new(&self.test_model_input).small()))
                            .child(div().flex_1().child(Input::new(&self.test_prompt_input).small()))
                            .child(
                                Button::new("gw-run-test")
                                    .label(self.tr("测试", "Test"))
                                    .small()
                                    .primary()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let m = this.test_model_input.read(cx).value().to_string().trim().to_string();
                                        let pr = this.test_prompt_input.read(cx).value().to_string();
                                        if m.is_empty() {
                                            this.notify("请输入测试模型或 group/<id>", true, cx);
                                            return;
                                        }
                                        let client = this.current_client(cx);
                                        let rt = this.rt.clone();
                                        cx.spawn(async move |this, cx| {
                                            let res = rt
                                                .spawn(async move { client.test_connectivity(&m, &pr).await })
                                                .await
                                                .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
                                            let _ = this.update(cx, |app, cx| {
                                                match res {
                                                    Ok(tr) => app.test_result = Some(tr),
                                                    Err(e) => app.notify(format!("{e}"), true, cx),
                                                }
                                                cx.notify();
                                            });
                                        })
                                        .detach();
                                    })),
                            ),
                    )
                    .when_some(self.test_result.as_ref(), |d, res| {
                        let (bg, fg, lbl) = if res.ok { (p.green_soft, p.green, "OK") } else { (p.red_soft, p.red, "ERR") };
                        d.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .text_size(px(12.0))
                                .child(self.pill(lbl, bg, fg))
                                .child(div().text_color(p.fg_2).child(format!(
                                    "{} · {}ms · {}/{}@{} · {}",
                                    res.status,
                                    res.latency_ms,
                                    res.provider,
                                    res.upstream_model,
                                    res.account,
                                    res.preview.as_deref().or(res.error.as_deref()).unwrap_or("")
                                ))),
                        )
                    }),
            )
            .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg_2).child(self.tr("实时请求日志", "Live request log")))
            .child(log_list)
    }

    /* ========================================================================
     * 5. Plugins & Bun Sidecar View
     * ====================================================================== */

    fn render_plugins(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p();
        let snap = self.snapshot.as_ref();
        let plugins = snap.map(|s| s.plugins.as_slice()).unwrap_or(&[]);
        let sidecar = snap.map(|s| &s.sidecar);

        let mut list = self.list_card();
        if plugins.is_empty() {
            list = list.child(
                div()
                    .p(px(26.0))
                    .flex()
                    .justify_center()
                    .text_size(px(12.5))
                    .text_color(p.muted)
                    .child(self.tr("暂无外部插件。支持 rquickjs 中间件 / 路由策略与 OpenCode 订阅插件。", "No plugins configured yet.")),
            );
        }
        for (i, pl) in plugins.iter().enumerate() {
            let pid_sw = pl.id.clone();
            let pid_rm = pl.id.clone();
            let is_prov = pl.kind == "provider";
            let has_agents = !pl.agents.is_empty();
            let badge_label = if is_prov {
                self.tr("供应商插件", "Provider").to_string()
            } else if has_agents {
                format!("{} ({})", self.tr("Agent 插件", "Agent"), pl.agents.len())
            } else {
                self.tr("中间件", "Middleware").to_string()
            };
            let agent_note = if has_agents {
                format!(" · agents: {}", pl.agents.join(", "))
            } else {
                String::new()
            };
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(16.0))
                    .py(px(12.0))
                    .when(i > 0, |d| d.border_t_1().border_color(p.line_2))
                    .child(self.badge(if is_prov { "P" } else if has_agents { "AG" } else { "JS" }, if is_prov { 0x0891b2 } else if has_agents { 0x10b981 } else { 0x6366f1 }, 28.0, 10.5))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child(pl.id.clone()))
                                    .child(self.pill(
                                        badge_label,
                                        if is_prov || has_agents { p.accent_soft } else { p.pill },
                                        if is_prov || has_agents { p.accent } else { p.fg_2 },
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(p.muted)
                                    .truncate()
                                    .child(format!("{}{agent_note} · {} calls · {:.2}ms", pl.path, pl.calls, pl.avg_micros / 1000.0)),
                            ),
                    )
                    .child(
                        Switch::new(SharedString::from(format!("pl-sw-{}", pl.id)))
                            .checked(pl.enabled)
                            .color(p.switch_on)
                            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                let id = pid_sw.clone();
                                let en = *checked;
                                this.run_action(
                                    format!("已更新 {id}"),
                                    move |c| Box::pin(async move { c.set_plugin_enabled(&id, en).await }),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("pl-rm-{}", pl.id)))
                            .label(self.tr("删除", "Delete"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let id = pid_rm.clone();
                                this.run_action(
                                    format!("已删除 {id}"),
                                    move |c| Box::pin(async move { c.delete_plugin(&id).await }),
                                    cx,
                                );
                            })),
                    ),
            );
        }

        let sc_running = sidecar.is_some_and(|s| s.running);
        let sc_label = if sc_running {
            format!("{} ({})", self.tr("运行中", "Running"), sidecar.map(|s| s.transport.as_str()).unwrap_or("stdio"))
        } else {
            self.tr("空闲 · 0 MB 内存", "Idle · 0 MB memory").to_string()
        };

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(list)
            .child(
                div().child(
                    Button::new("btn-toggle-add-plug")
                        .label(self.tr("＋ 添加插件", "＋ Add plugin"))
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_add_plugin = !this.show_add_plugin;
                            cx.notify();
                        })),
                ),
            )
            .when(self.show_add_plugin, |d| {
                d.child(
                    div()
                        .bg(p.card)
                        .border_1()
                        .border_color(p.line)
                        .rounded(px(12.0))
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(8.0))
                                .child(div().w(px(160.0)).child(Input::new(&self.plug_id_input).small()))
                                .child(div().flex_1().child(Input::new(&self.plug_path_input).small()))
                                .child(
                                    Button::new("plug-kind-cycle")
                                        .label(PLUGIN_KINDS[self.plug_kind_idx])
                                        .small()
                                        .outline()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.plug_kind_idx = (this.plug_kind_idx + 1) % PLUGIN_KINDS.len();
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("plug-submit")
                                        .label(self.tr("添加", "Add"))
                                        .small()
                                        .primary()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let id = this.plug_id_input.read(cx).value().to_string().trim().to_string();
                                            let path = this.plug_path_input.read(cx).value().to_string().trim().to_string();
                                            let kind = PLUGIN_KINDS[this.plug_kind_idx].to_string();
                                            if id.is_empty() || path.is_empty() {
                                                this.notify("请填写插件 ID 和路径", true, cx);
                                                return;
                                            }
                                            this.show_add_plugin = false;
                                            this.run_action(
                                                format!("已添加插件 {id}"),
                                                move |c| Box::pin(async move { c.create_plugin(&id, &path, &kind).await }),
                                                cx,
                                            );
                                        })),
                                ),
                        ),
                )
            })
            // Bun Sidecar card
            .child(
                div()
                    .pt(px(8.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg_2).child(self.tr("OpenCode 订阅运行时 (Bun Sidecar)", "OpenCode Runtime (Bun Sidecar)")))
                    .child(self.pill(sc_label, if sc_running { p.green_soft } else { p.pill }, if sc_running { p.green } else { p.muted })),
            )
            .child(
                div()
                    .bg(p.card)
                    .border_1()
                    .border_color(p.line)
                    .rounded(px(12.0))
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(div().flex_1().text_size(px(12.0)).text_color(p.muted).child(self.tr(
                                "未启用任何 OpenCode 供应商插件时不会启动 Bun 进程，保持零额外内存占用。",
                                "Bun is never spawned while no OpenCode provider plugin is enabled (zero overhead).",
                            )))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(8.0))
                                    .child(
                                        Button::new("sc-discover")
                                            .label(self.tr("扫描发现", "Discover"))
                                            .small()
                                            .outline()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let client = this.current_client(cx);
                                                let rt = this.rt.clone();
                                                cx.spawn(async move |this, cx| {
                                                    let res = rt
                                                        .spawn(async move { client.sidecar_providers(false).await })
                                                        .await
                                                        .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
                                                    let _ = this.update(cx, |app, cx| {
                                                        match res {
                                                            Ok(items) => {
                                                                app.discovered_providers = items;
                                                                app.notify("已刷新发现列表", false, cx);
                                                            }
                                                            Err(e) => app.notify(format!("{e}"), true, cx),
                                                        }
                                                        cx.notify();
                                                    });
                                                })
                                                .detach();
                                            })),
                                    )
                                    .child(
                                        Button::new("sc-sync")
                                            .label(self.tr("同步到供应商", "Sync"))
                                            .small()
                                            .primary()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let client = this.current_client(cx);
                                                let rt = this.rt.clone();
                                                cx.spawn(async move |this, cx| {
                                                    let res = rt
                                                        .spawn(async move { client.sidecar_providers(true).await })
                                                        .await
                                                        .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
                                                    let _ = this.update(cx, |app, cx| {
                                                        match res {
                                                            Ok(items) => {
                                                                app.discovered_providers = items;
                                                                app.refresh(cx);
                                                                app.notify("已同步订阅供应商", false, cx);
                                                            }
                                                            Err(e) => app.notify(format!("{e}"), true, cx),
                                                        }
                                                        cx.notify();
                                                    });
                                                })
                                                .detach();
                                            })),
                                    ),
                            ),
                    )
                    .when(!self.discovered_providers.is_empty(), |d| {
                        d.child(div().flex().flex_col().gap(px(6.0)).children(self.discovered_providers.iter().map(|sp| {
                            let sp_id = sp.id.clone();
                            let pm = lookup_provider_meta(&sp.id, "");
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(8.0))
                                .bg(p.card_2)
                                .border_1()
                                .border_color(p.line_2)
                                .child(self.badge(pm.glyph, pm.color, 20.0, 9.5))
                                .child(div().w(px(120.0)).text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child(sp.name.clone()))
                                .child(div().flex_1().text_size(px(11.5)).text_color(p.muted).truncate().child(sp.models.join(", ")))
                                .child(div().w(px(180.0)).child(Input::new(&self.sidecar_key_input).small()))
                                .child(
                                    Button::new(SharedString::from(format!("sc-key-{sp_id}")))
                                        .label(self.tr("保存 Key", "Save key"))
                                        .small()
                                        .outline()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let key = this.sidecar_key_input.read(cx).value().to_string().trim().to_string();
                                            if key.is_empty() {
                                                return;
                                            }
                                            let id = sp_id.clone();
                                            this.run_action(
                                                format!("已保存 {id} 凭据"),
                                                move |c| Box::pin(async move { c.sidecar_set_apikey(&id, "main", &key).await }),
                                                cx,
                                            );
                                        })),
                                )
                        })))
                    }),
            )
    }

    /* ========================================================================
     * 6. Settings View (Appearance, Language, Local/Remote Connection, Config)
     * ====================================================================== */

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p();
        let is_managed = self.supervisor.is_managed();
        let cfg_path = self
            .snapshot
            .as_ref()
            .and_then(|s| s.status.config_path.clone())
            .or_else(|| self.local_hint.config_path.as_ref().map(|p| p.display().to_string()))
            .unwrap_or_else(|| "—".into());
        let version = self.snapshot.as_ref().map(|s| s.status.version.as_str()).unwrap_or("0.1.0");

        let list = self
            .list_card()
            // Appearance
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(16.0))
                    .py(px(14.0))
                    .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(p.fg).child(self.tr("外观", "Appearance")))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(4.0))
                            .child(
                                Button::new("set-dark")
                                    .label(self.tr("深色", "Dark"))
                                    .small()
                                    .when(self.dark_mode, |b| b.primary())
                                    .when(!self.dark_mode, |b| b.ghost())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dark_mode = true;
                                        Theme::change(ThemeMode::Dark, Some(window), cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("set-light")
                                    .label(self.tr("浅色", "Light"))
                                    .small()
                                    .when(!self.dark_mode, |b| b.primary())
                                    .when(self.dark_mode, |b| b.ghost())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dark_mode = false;
                                        Theme::change(ThemeMode::Light, Some(window), cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            // Language
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(16.0))
                    .py(px(14.0))
                    .border_t_1()
                    .border_color(p.line_2)
                    .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(p.fg).child(self.tr("语言", "Language")))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(4.0))
                            .child(
                                Button::new("set-lang-zh")
                                    .label("简体中文")
                                    .small()
                                    .when(self.lang == Lang::Zh, |b| b.primary())
                                    .when(self.lang != Lang::Zh, |b| b.ghost())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.lang = Lang::Zh;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("set-lang-en")
                                    .label("English")
                                    .small()
                                    .when(self.lang == Lang::En, |b| b.primary())
                                    .when(self.lang != Lang::En, |b| b.ghost())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.lang = Lang::En;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            // Connection mode (Local / Remote)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .px(px(16.0))
                    .py(px(14.0))
                    .border_t_1()
                    .border_color(p.line_2)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(p.fg).child(self.tr("服务连接", "Daemon connection")))
                                    .child(div().text_size(px(12.0)).text_color(p.muted).child(self.attached_label.clone())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(4.0))
                                    .child(
                                        Button::new("set-mode-local")
                                            .label(self.tr("本地托管", "Local"))
                                            .small()
                                            .when(self.mode == ConnectionMode::Local, |b| b.primary())
                                            .when(self.mode != ConnectionMode::Local, |b| b.ghost())
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.mode = ConnectionMode::Local;
                                                let url = this.local_hint.base_url.clone();
                                                let tok = this.local_hint.admin_token.clone();
                                                this.url_input.update(cx, |st, cx| st.set_value(url, window, cx));
                                                this.token_input.update(cx, |st, cx| st.set_value(tok, window, cx));
                                                this.connect_or_start(true, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("set-mode-remote")
                                            .label(self.tr("远程服务", "Remote"))
                                            .small()
                                            .when(self.mode == ConnectionMode::Remote, |b| b.primary())
                                            .when(self.mode != ConnectionMode::Remote, |b| b.ghost())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.mode = ConnectionMode::Remote;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .child(div().flex_1().child(Input::new(&self.url_input).small()))
                            .child(div().w(px(210.0)).child(Input::new(&self.token_input).small()))
                            .child(
                                Button::new("set-connect")
                                    .label(self.tr("连接", "Connect"))
                                    .small()
                                    .primary()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let auto = this.mode == ConnectionMode::Local;
                                        this.connect_or_start(auto, cx);
                                    })),
                            ),
                    )
                    .when(is_managed, |d| {
                        d.child(
                            div().child(
                                Button::new("set-stop-managed")
                                    .label(self.tr("停止本地托管服务", "Stop managed daemon"))
                                    .small()
                                    .danger()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.supervisor.stop();
                                        this.attached_label = "未连接".into();
                                        this.snapshot = None;
                                        this.notify("已停止本地托管服务", false, cx);
                                    })),
                            ),
                        )
                    }),
            )
            // Config reload
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(16.0))
                    .py(px(14.0))
                    .border_t_1()
                    .border_color(p.line_2)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(p.fg).child(self.tr("配置管理", "Configuration")))
                            .child(div().text_size(px(11.5)).text_color(p.muted).child(cfg_path)),
                    )
                    .child(
                        Button::new("set-reload-cfg")
                            .label(self.tr("重新加载配置", "Reload config"))
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.run_action("配置已重新加载", |c| Box::pin(async move { c.reload_config().await }), cx);
                            })),
                    ),
            )
            // Version
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(16.0))
                    .py(px(14.0))
                    .border_t_1()
                    .border_color(p.line_2)
                    .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(p.fg).child("sparrow"))
                    .child(div().text_size(px(12.0)).text_color(p.muted).child(format!(
                        "{} {version} · {}",
                        self.tr("版本", "Version"),
                        extract_host(&self.local_hint.base_url)
                    ))),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        Button::new("set-back")
                            .label(self.tr("← 返回", "← Back"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tab = this.prev_tab;
                                cx.notify();
                            })),
                    )
                    .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).text_color(p.fg).child(self.tr("设置", "Settings"))),
            )
            .child(list)
    }
}

impl Render for SparrowApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p();
        let body = match self.tab {
            Tab::Agents => self.render_agents(cx).into_any_element(),
            Tab::Providers => self.render_providers(cx).into_any_element(),
            Tab::Routing => self.render_routing(cx).into_any_element(),
            Tab::Gateway => self.render_gateway(cx).into_any_element(),
            Tab::Plugins => self.render_plugins(cx).into_any_element(),
            Tab::Settings => self.render_settings(cx).into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.fg)
            .child(self.render_header(cx))
            .child(
                div()
                    .flex_1()
                    .overflow_y_scrollbar()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(960.0))
                            .px(px(20.0))
                            .py(px(20.0))
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .when_some(self.banner.as_ref(), |d, (msg, is_err)| {
                                d.child(
                                    div()
                                        .px(px(14.0))
                                        .py(px(8.0))
                                        .rounded(px(9.0))
                                        .bg(if *is_err { p.red_soft } else { p.green_soft })
                                        .text_color(if *is_err { p.red } else { p.green })
                                        .text_size(px(12.5))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .child(msg.clone())
                                        .child(
                                            Button::new("dismiss-banner")
                                                .label("×")
                                                .small()
                                                .ghost()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.banner = None;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            })
                            .when(self.busy, |d| {
                                d.child(div().text_size(px(11.5)).text_color(p.faint).child(self.tr("处理中…", "Working…")))
                            })
                            .child(body),
                    ),
            )
    }
}
