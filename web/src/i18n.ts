export type Lang = "zh" | "en";

const LANG_KEY = "sparrow_lang";
const THEME_KEY = "sparrow_theme";

export function loadLang(): Lang {
  const v = localStorage.getItem(LANG_KEY);
  return v === "en" ? "en" : "zh";
}

export function saveLang(lang: Lang): void {
  localStorage.setItem(LANG_KEY, lang);
}

export type Theme = "dark" | "light";

export function loadTheme(): Theme {
  const v = localStorage.getItem(THEME_KEY);
  return v === "light" ? "light" : "dark";
}

export function saveTheme(theme: Theme): void {
  localStorage.setItem(THEME_KEY, theme);
  document.documentElement.setAttribute("data-theme", theme);
}

export function protocolLabel(proto: string): string {
  switch (proto) {
    case "openai_chat":
      return "OpenAI Chat";
    case "openai_responses":
      return "OpenAI Responses";
    case "anthropic":
      return "Anthropic Messages";
    case "gemini":
      return "Google Gemini";
    default:
      return proto;
  }
}

export function strategyLabel(strategy: string, lang: Lang): string {
  switch (strategy) {
    case "order":
      return lang === "zh" ? "按顺序" : "Priority order";
    case "rotate":
      return lang === "zh" ? "轮询" : "Round-robin";
    case "weight":
      return lang === "zh" ? "按权重" : "Weighted";
    case "usage":
      return lang === "zh" ? "按用量" : "Least used";
    default:
      return strategy;
  }
}

export function strategyDesc(strategy: string, lang: Lang): string {
  switch (strategy) {
    case "order":
      return lang === "zh"
        ? "按列表顺序优先使用第一个可用成员；首字节前遇限流或 5xx 自动顺延切换。"
        : "Tries members in order; fails over before TTFB on 429 or 5xx.";
    case "rotate":
      return lang === "zh"
        ? "每次请求轮流分配给下一个可用成员，均匀分摊负载。"
        : "Distributes each request to the next available member evenly.";
    case "weight":
      return lang === "zh"
        ? "按成员权重比例分配流量；冷却中的成员自动排到末尾。"
        : "Balances traffic proportionally to member weights.";
    case "usage":
      return lang === "zh"
        ? "优先选择当前请求量/并发最低的成员，避开繁忙账号。"
        : "Picks the member with the lowest usage and active load.";
    default:
      return lang === "zh"
        ? `自定义路由策略（${strategy}）：由 rquickjs 插件动态排序候选列表。`
        : `Custom routing strategy (${strategy}) executed via rquickjs plugin.`;
  }
}

const DICT = {
  zh: {
    nav_agents: "Agent",
    nav_providers: "供应商",
    nav_routing: "路由",
    nav_gateway: "网关",
    nav_plugins: "插件",
    settings: "设置",
    back: "返回",
    refresh: "刷新",
    toggle_theme: "切换深浅色",
    close: "关闭",
    cancel: "取消",
    save: "保存",
    add: "添加",
    edit: "编辑",
    delete: "删除",
    repair: "修复",
    test: "测试",
    testing: "测试中…",
    copy: "复制",
    copied: "已复制",
    search: "搜索",
    empty: "暂无数据",

    // Login
    login_desc: "输入 config.toml 中的 admin_token 以继续。",
    login_btn: "登录",
    login_err: "管理密钥无效。",
    sign_out: "退出登录",

    // Agents
    agents_lead: "打开「接入」后，sparrow 中配置的模型会作为 sparrow 供应商出现在 agent 的模型列表里；也可在此直接选模型。",
    connected: "已接入",
    disconnected: "未接入",
    drifted: "配置已漂移",
    not_installed: "未安装",
    models_count: "模型",
    pick_model: "选择模型…",
    pick_search: "筛选，或直接输入模型 ID…",
    use_default: "默认",
    use_default_desc: "使用 Agent 自带默认模型",
    group_section: "路由组",
    remote_override: "自定义网关地址（可选）",
    remote_override_ph: "留空使用当前服务地址，如 http://192.168.1.10:8787",
    agent_connected_toast: "已接入",
    agent_disconnected_toast: "已断开",
    agent_model_updated: "已更新模型为",

    // Providers
    add_provider: "＋ 添加供应商",
    find_provider: "查找供应商…",
    cat_provider: "供应商",
    cat_relay: "中转 · 一个密钥背后多家供应商",
    cat_local: "本机 / 自定义",
    no_providers: "还没有配置任何供应商，点击下方「＋ 添加供应商」开始。",
    provider_id: "供应商 ID",
    protocol: "协议类型",
    base_url: "接口地址 (Base URL)",
    account_strategy: "多账号策略",
    models_label: "模型列表",
    add_model_ph: "输入模型 ID 后回车添加",
    accounts_label: "账号池",
    add_account: "＋ 添加账号",
    account_id_ph: "账号 ID",
    api_key_ph: "粘贴 API Key（可留空，如本机 Ollama）",
    key_configured_keep_ph: "已配置密钥（留空保持不变）",
    weight: "权重",
    reset_cooldown: "重置冷却",
    ready: "就绪",
    cooldown: "冷却中",
    disabled: "已禁用",
    test_conn: "测试连接",
    plugin_provider: "插件供应商",
    provider_added: "供应商已添加",
    provider_saved: "供应商已保存",
    provider_deleted: "供应商已删除",
    cooldown_reset: "已重置冷却状态",
    key_optional: "本机服务通常无需 API Key，留空即可。",
    first_models_hint: "已预填常用模型，添加后可随时增删。",
    accounts_count: "个账号",

    // Routing
    rt_badge: "路由",
    rt_live: "实时 · 网关正在做的决定",
    rt_groups: "路由组",
    rt_group_hint: "Agent 当作一个模型来选",
    rt_new_group: "新建组",
    rt_edit_group: "编辑路由组",
    rt_first_choice: "排第一",
    rt_reqs: "请求",
    rt_failovers: "改道",
    rt_latency: "最近延迟",
    rt_trace_title: "最近一个请求是怎么路由的",
    rt_trace_empty: "还没有请求记录，向网关发起请求后会在这里实时显示路由轨迹。",
    rt_key_label: "个 Key",
    rt_responding: "最近响应",
    rt_cooling: "限流 · 恢复中",
    rt_no_groups: "还没有路由组。点击右上角「新建组」把多个模型聚合为一个统一名称。",
    rt_group_id: "路由组 ID",
    rt_strategy: "路由策略",
    rt_members: "候选成员",
    rt_pick_to_add: "点击下方模型快速加入",
    rt_no_members: "还没有成员，点击下方模型添加。",
    rt_group_saved: "路由组已保存",
    rt_group_deleted: "路由组已删除",

    // Gateway
    gw_status: "网关状态",
    gw_running: "运行中",
    gw_listen: "监听地址",
    gw_uds: "本地 Socket",
    gw_uptime: "运行时长",
    gw_endpoints: "协议端点",
    gw_tester: "连通性测试",
    gw_prompt_ph: "测试提示词",
    gw_logs: "实时请求日志",
    gw_waiting: "等待网关请求…",
    gw_model_col: "模型",
    gw_target_col: "上游 / 账号",
    gw_status_col: "状态",
    gw_latency_col: "耗时",
    gw_failover_col: "改道",

    // Plugins
    pl_add: "＋ 添加插件",
    pl_empty: "暂无外部插件。支持 rquickjs 中间件 / 路由策略与 OpenCode 订阅插件。",
    pl_middleware: "中间件",
    pl_provider: "供应商插件",
    pl_strategy: "路由策略",
    pl_calls: "次调用",
    pl_fails: "次失败",
    pl_id: "插件 ID",
    pl_path: "文件 / 包路径",
    pl_kind: "类型",
    pl_added: "插件已添加",
    pl_deleted: "插件已删除",
    sc_title: "OpenCode 订阅运行时 (Bun Sidecar)",
    sc_idle: "空闲 · 0 MB 内存",
    sc_running: "运行中",
    sc_discover: "扫描发现",
    sc_sync: "同步到供应商",
    sc_hint: "未启用任何 OpenCode 供应商插件时不会启动 Bun 进程，保持零额外内存占用。",
    sc_key_ph: "输入 API Key 登录",
    sc_sign_in: "保存 Key",
    sc_synced: "已同步订阅供应商",

    // Settings
    set_appearance: "外观",
    set_dark: "深色",
    set_light: "浅色",
    set_language: "语言",
    set_config: "配置管理",
    set_reload: "重新加载配置",
    set_reloaded: "配置已重新加载",
    set_session: "访问会话",
    set_session_desc: "当前浏览器已使用 admin_token 登录管理接口。",
    set_version: "版本",
  },
  en: {
    nav_agents: "Agents",
    nav_providers: "Providers",
    nav_routing: "Routing",
    nav_gateway: "Gateway",
    nav_plugins: "Plugins",
    settings: "Settings",
    back: "Back",
    refresh: "Refresh",
    toggle_theme: "Toggle theme",
    close: "Close",
    cancel: "Cancel",
    save: "Save",
    add: "Add",
    edit: "Edit",
    delete: "Delete",
    repair: "Repair",
    test: "Test",
    testing: "Testing…",
    copy: "Copy",
    copied: "Copied",
    search: "Search",
    empty: "Nothing here yet",

    login_desc: "Enter your admin_token from config.toml to continue.",
    login_btn: "Sign in",
    login_err: "Invalid admin token.",
    sign_out: "Sign out",

    agents_lead: "Switch an agent on and the models you set up in sparrow show up as the sparrow provider in its own model list; or pick its model right here.",
    connected: "Connected",
    disconnected: "Not connected",
    drifted: "Drifted",
    not_installed: "Not installed",
    models_count: "Models",
    pick_model: "Pick model…",
    pick_search: "Filter, or type any model id…",
    use_default: "Default",
    use_default_desc: "Use the agent's built-in default",
    group_section: "Routing groups",
    remote_override: "Custom gateway URL (optional)",
    remote_override_ph: "Blank = current server, e.g. http://192.168.1.10:8787",
    agent_connected_toast: "Connected",
    agent_disconnected_toast: "Disconnected",
    agent_model_updated: "Updated model to",

    add_provider: "＋ Add provider",
    find_provider: "Find a provider…",
    cat_provider: "Providers",
    cat_relay: "Relays · one key for many providers",
    cat_local: "Local / Custom",
    no_providers: "No providers configured yet. Click “＋ Add provider” below to get started.",
    provider_id: "Provider ID",
    protocol: "Protocol",
    base_url: "Base URL",
    account_strategy: "Account strategy",
    models_label: "Models",
    add_model_ph: "Type model ID and press Enter",
    accounts_label: "Accounts",
    add_account: "＋ Add account",
    account_id_ph: "Account ID",
    api_key_ph: "Paste API Key (optional for local Ollama)",
    key_configured_keep_ph: "Key configured (leave empty to keep)",
    weight: "Weight",
    reset_cooldown: "Reset cooldown",
    ready: "Ready",
    cooldown: "Cooldown",
    disabled: "Disabled",
    test_conn: "Test",
    plugin_provider: "Plugin provider",
    provider_added: "Provider added",
    provider_saved: "Provider saved",
    provider_deleted: "Provider deleted",
    cooldown_reset: "Cooldown reset",
    key_optional: "Local servers usually need no API key.",
    first_models_hint: "Popular models are pre-filled; edit anytime later.",
    accounts_count: "accounts",

    rt_badge: "Routing",
    rt_live: "Live · decisions the gateway is making",
    rt_groups: "Routing groups",
    rt_group_hint: "Agents pick one as a single model",
    rt_new_group: "New group",
    rt_edit_group: "Edit group",
    rt_first_choice: "First choice",
    rt_reqs: "Requests",
    rt_failovers: "Failovers",
    rt_latency: "Last latency",
    rt_trace_title: "How the latest request was routed",
    rt_trace_empty: "No requests yet. Send a request through the gateway to see live routing traces.",
    rt_key_label: "keys",
    rt_responding: "Last hit",
    rt_cooling: "Cooling down",
    rt_no_groups: "No routing groups yet. Click “New group” to combine models under one name.",
    rt_group_id: "Group ID",
    rt_strategy: "Strategy",
    rt_members: "Members",
    rt_pick_to_add: "Click a model below to add",
    rt_no_members: "No members yet. Click a model below to add.",
    rt_group_saved: "Group saved",
    rt_group_deleted: "Group deleted",

    gw_status: "Gateway status",
    gw_running: "Running",
    gw_listen: "Listen address",
    gw_uds: "Local socket",
    gw_uptime: "Uptime",
    gw_endpoints: "Protocol endpoints",
    gw_tester: "Connectivity tester",
    gw_prompt_ph: "Probe prompt",
    gw_logs: "Live request log",
    gw_waiting: "Waiting for requests…",
    gw_model_col: "Model",
    gw_target_col: "Upstream / Account",
    gw_status_col: "Status",
    gw_latency_col: "Latency",
    gw_failover_col: "Failover",

    pl_add: "＋ Add plugin",
    pl_empty: "No plugins configured yet. Supports rquickjs middleware / strategies and OpenCode plugins.",
    pl_middleware: "Middleware",
    pl_provider: "Provider",
    pl_strategy: "Strategy",
    pl_calls: "calls",
    pl_fails: "failures",
    pl_id: "Plugin ID",
    pl_path: "File / package path",
    pl_kind: "Kind",
    pl_added: "Plugin added",
    pl_deleted: "Plugin deleted",
    sc_title: "OpenCode Runtime (Bun Sidecar)",
    sc_idle: "Idle · 0 MB memory",
    sc_running: "Running",
    sc_discover: "Discover",
    sc_sync: "Sync providers",
    sc_hint: "Bun is never spawned while no OpenCode provider plugin is enabled (zero overhead).",
    sc_key_ph: "Enter API key",
    sc_sign_in: "Save key",
    sc_synced: "Synced sidecar providers",

    set_appearance: "Appearance",
    set_dark: "Dark",
    set_light: "Light",
    set_language: "Language",
    set_config: "Configuration",
    set_reload: "Reload config",
    set_reloaded: "Config reloaded",
    set_session: "Session",
    set_session_desc: "Authenticated with admin_token in this browser.",
    set_version: "Version",
  },
} as const;

export type DictKey = keyof typeof DICT.zh;

export function t(lang: Lang, key: DictKey): string {
  return DICT[lang][key] ?? DICT.en[key] ?? key;
}
