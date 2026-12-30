//! Provider preset catalog, brand colors, display metadata, and zh/en labels
//! shared across the Sparrow GPUI desktop UI.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetCategory {
    Provider,
    Relay,
    Local,
}

#[derive(Debug, Clone, Copy)]
pub struct ProviderPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub host: &'static str,
    pub category: PresetCategory,
    pub protocol: &'static str,
    pub base_url: &'static str,
    pub default_models: &'static [&'static str],
    pub color: u32,
    pub glyph: &'static str,
    pub requires_key: bool,
    pub note_zh: Option<&'static str>,
    pub note_en: Option<&'static str>,
}

pub const PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        id: "anthropic",
        name: "Anthropic",
        host: "api.anthropic.com",
        category: PresetCategory::Provider,
        protocol: "anthropic",
        base_url: "https://api.anthropic.com",
        default_models: &["claude-sonnet-4-5", "claude-opus-4-5", "claude-haiku-4-5"],
        color: 0xd97757,
        glyph: "A",
        requires_key: true,
        note_zh: None,
        note_en: None,
    },
    ProviderPreset {
        id: "openai",
        name: "OpenAI",
        host: "api.openai.com",
        category: PresetCategory::Provider,
        protocol: "openai_responses",
        base_url: "https://api.openai.com/v1",
        default_models: &["gpt-5", "gpt-4.1", "gpt-4.1-mini"],
        color: 0x10a37f,
        glyph: "O",
        requires_key: true,
        note_zh: None,
        note_en: None,
    },
    ProviderPreset {
        id: "gemini",
        name: "Google Gemini",
        host: "generativelanguage.googleapis.com",
        category: PresetCategory::Provider,
        protocol: "gemini",
        base_url: "https://generativelanguage.googleapis.com",
        default_models: &["gemini-2.5-pro", "gemini-2.5-flash"],
        color: 0x4285f4,
        glyph: "G",
        requires_key: true,
        note_zh: Some("Gemini Developer API"),
        note_en: Some("Gemini Developer API"),
    },
    ProviderPreset {
        id: "deepseek",
        name: "DeepSeek",
        host: "api.deepseek.com",
        category: PresetCategory::Provider,
        protocol: "openai_chat",
        base_url: "https://api.deepseek.com/v1",
        default_models: &["deepseek-chat", "deepseek-reasoner"],
        color: 0x4d6bfe,
        glyph: "D",
        requires_key: true,
        note_zh: None,
        note_en: None,
    },
    ProviderPreset {
        id: "kimi",
        name: "Kimi",
        host: "api.moonshot.ai",
        category: PresetCategory::Provider,
        protocol: "openai_chat",
        base_url: "https://api.moonshot.ai/v1",
        default_models: &["kimi-k2-0711-preview", "moonshot-v1-128k"],
        color: 0x52525b,
        glyph: "K",
        requires_key: true,
        note_zh: None,
        note_en: None,
    },
    ProviderPreset {
        id: "zhipu",
        name: "Zhipu GLM",
        host: "open.bigmodel.cn",
        category: PresetCategory::Provider,
        protocol: "openai_chat",
        base_url: "https://open.bigmodel.cn/api/paas/v4",
        default_models: &["glm-4.5", "glm-4.5-air"],
        color: 0x3859ff,
        glyph: "Z",
        requires_key: true,
        note_zh: None,
        note_en: None,
    },
    ProviderPreset {
        id: "qwen",
        name: "Qwen",
        host: "dashscope.aliyuncs.com",
        category: PresetCategory::Provider,
        protocol: "openai_chat",
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        default_models: &["qwen3-coder-plus", "qwen-max"],
        color: 0x6b5ce7,
        glyph: "Q",
        requires_key: true,
        note_zh: None,
        note_en: None,
    },
    ProviderPreset {
        id: "minimax",
        name: "MiniMax",
        host: "api.minimax.io",
        category: PresetCategory::Provider,
        protocol: "openai_chat",
        base_url: "https://api.minimax.io/v1",
        default_models: &["MiniMax-M1", "MiniMax-Text-01"],
        color: 0xe2476a,
        glyph: "M",
        requires_key: true,
        note_zh: None,
        note_en: None,
    },
    ProviderPreset {
        id: "xai",
        name: "xAI",
        host: "api.x.ai",
        category: PresetCategory::Provider,
        protocol: "openai_chat",
        base_url: "https://api.x.ai/v1",
        default_models: &["grok-4", "grok-3-mini"],
        color: 0x3f3f46,
        glyph: "X",
        requires_key: true,
        note_zh: None,
        note_en: None,
    },
    ProviderPreset {
        id: "groq",
        name: "Groq",
        host: "api.groq.com",
        category: PresetCategory::Provider,
        protocol: "openai_chat",
        base_url: "https://api.groq.com/openai/v1",
        default_models: &["llama-3.3-70b-versatile", "qwen-qwq-32b"],
        color: 0xf55036,
        glyph: "g",
        requires_key: true,
        note_zh: None,
        note_en: None,
    },
    ProviderPreset {
        id: "mistral",
        name: "Mistral",
        host: "api.mistral.ai",
        category: PresetCategory::Provider,
        protocol: "openai_chat",
        base_url: "https://api.mistral.ai/v1",
        default_models: &["mistral-large-latest", "codestral-latest"],
        color: 0xf59e0b,
        glyph: "m",
        requires_key: true,
        note_zh: None,
        note_en: None,
    },
    // Relays
    ProviderPreset {
        id: "openrouter",
        name: "OpenRouter",
        host: "openrouter.ai",
        category: PresetCategory::Relay,
        protocol: "openai_chat",
        base_url: "https://openrouter.ai/api/v1",
        default_models: &["anthropic/claude-sonnet-4.5", "openai/gpt-5", "google/gemini-2.5-pro"],
        color: 0x6366f1,
        glyph: "R",
        requires_key: true,
        note_zh: None,
        note_en: None,
    },
    ProviderPreset {
        id: "siliconflow",
        name: "SiliconFlow",
        host: "api.siliconflow.cn",
        category: PresetCategory::Relay,
        protocol: "openai_chat",
        base_url: "https://api.siliconflow.cn/v1",
        default_models: &["deepseek-ai/DeepSeek-V3", "Qwen/Qwen3-Coder-480B-A35B-Instruct"],
        color: 0x7c3aed,
        glyph: "S",
        requires_key: true,
        note_zh: None,
        note_en: None,
    },
    ProviderPreset {
        id: "aihubmix",
        name: "AiHubMix",
        host: "aihubmix.com",
        category: PresetCategory::Relay,
        protocol: "openai_chat",
        base_url: "https://aihubmix.com/v1",
        default_models: &["claude-sonnet-4-5", "gpt-4.1", "gemini-2.5-pro"],
        color: 0x2563eb,
        glyph: "H",
        requires_key: true,
        note_zh: None,
        note_en: None,
    },
    ProviderPreset {
        id: "302ai",
        name: "302.AI",
        host: "api.302.ai",
        category: PresetCategory::Relay,
        protocol: "openai_chat",
        base_url: "https://api.302.ai/v1",
        default_models: &["claude-sonnet-4-5", "gpt-4.1"],
        color: 0x8b5cf6,
        glyph: "3",
        requires_key: true,
        note_zh: None,
        note_en: None,
    },
    // Local / Custom
    ProviderPreset {
        id: "ollama",
        name: "Ollama",
        host: "localhost:11434",
        category: PresetCategory::Local,
        protocol: "openai_chat",
        base_url: "http://127.0.0.1:11434/v1",
        default_models: &["qwen3-coder", "llama3.3"],
        color: 0x64748b,
        glyph: "L",
        requires_key: false,
        note_zh: Some("本机模型服务"),
        note_en: Some("your local models"),
    },
    ProviderPreset {
        id: "lmstudio",
        name: "LM Studio",
        host: "localhost:1234",
        category: PresetCategory::Local,
        protocol: "openai_chat",
        base_url: "http://127.0.0.1:1234/v1",
        default_models: &["local-model"],
        color: 0x475569,
        glyph: "M",
        requires_key: false,
        note_zh: Some("本机端口 :1234"),
        note_en: Some("local server on :1234"),
    },
    ProviderPreset {
        id: "custom",
        name: "自定义 / Custom",
        host: "any compatible URL",
        category: PresetCategory::Local,
        protocol: "openai_chat",
        base_url: "https://",
        default_models: &[],
        color: 0x52525b,
        glyph: "+",
        requires_key: true,
        note_zh: Some("任意兼容的 URL"),
        note_en: Some("any compatible URL"),
    },
];

pub struct ProviderMeta {
    pub name: String,
    pub host: String,
    pub color: u32,
    pub glyph: String,
}

pub fn extract_host(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let no_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    no_scheme.split('/').next().unwrap_or(no_scheme).to_string()
}

pub fn lookup_provider_meta(id: &str, base_url: &str) -> ProviderMeta {
    let lower = id.to_lowercase();
    let host = extract_host(base_url);
    if let Some(p) = PRESETS.iter().find(|p| {
        p.id != "custom"
            && (lower == p.id
                || lower.starts_with(&format!("{}-", p.id))
                || lower.starts_with(&format!("{}_", p.id))
                || (!host.is_empty() && host.contains(p.host)))
    }) {
        return ProviderMeta {
            name: if lower == p.id { p.name.to_string() } else { id.to_string() },
            host: if host.is_empty() { p.host.to_string() } else { host },
            color: p.color,
            glyph: p.glyph.to_string(),
        };
    }
    const PALETTE: [u32; 7] = [0x4f46e5, 0x0891b2, 0x059669, 0xd97706, 0xdb2777, 0x7c3aed, 0x64748b];
    let hash = id.bytes().fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
    let glyph = id.chars().next().map(|c| c.to_ascii_uppercase().to_string()).unwrap_or_else(|| "?".into());
    ProviderMeta {
        name: id.to_string(),
        host: if host.is_empty() { "custom".into() } else { host },
        color: PALETTE[hash % PALETTE.len()],
        glyph,
    }
}

pub struct AgentMeta {
    pub name: String,
    pub color: u32,
    pub glyph: String,
    pub desc_zh: String,
    pub desc_en: String,
}

fn parse_hex_color(hex: &str) -> Option<u32> {
    let clean = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if clean.len() == 6 {
        u32::from_str_radix(clean, 16).ok()
    } else {
        None
    }
}

pub fn agent_meta(id: &str) -> AgentMeta {
    match id.to_lowercase().as_str() {
        "claude" | "claude-code" | "cc" => AgentMeta {
            name: "Claude Code".into(),
            color: 0xd97757,
            glyph: "C".into(),
            desc_zh: "在 /model 里切换 opus · sonnet · haiku 档位".into(),
            desc_en: "switch the opus · sonnet · haiku tiers in /model".into(),
        },
        "codex" => AgentMeta {
            name: "Codex".into(),
            color: 0x3b82f6,
            glyph: ">_".into(),
            desc_zh: "写入 Codex 配置并出现在 /model 列表里".into(),
            desc_en: "models in Codex's /model".into(),
        },
        "opencode" | "oc" => AgentMeta {
            name: "OpenCode".into(),
            color: 0x52525b,
            glyph: "OC".into(),
            desc_zh: "写入 OpenCode 配置并出现在 /models 列表里".into(),
            desc_en: "models in OpenCode's /models".into(),
        },
        "dsh" | "deepseek-harness" => AgentMeta {
            name: "DeepSeek Harness".into(),
            color: 0x4d6bfe,
            glyph: "DH".into(),
            desc_zh: "写入 cordis.patch.yml · 支持 DSH CLI 与桌面端".into(),
            desc_en: "writes cordis.patch.yml for DSH CLI & Desktop".into(),
        },
        "ds-bot" | "dsbot" | "deepseek-bot" => AgentMeta {
            name: "DS Bot".into(),
            color: 0x2563eb,
            glyph: "DB".into(),
            desc_zh: "写入 DS-Bot 的 cordis.patch.yml · 新建 Bot 默认使用".into(),
            desc_en: "writes DS-Bot cordis.patch.yml for new Bots".into(),
        },
        _ => AgentMeta {
            name: id.to_string(),
            color: 0x64748b,
            glyph: id.chars().take(2).collect::<String>().to_ascii_uppercase(),
            desc_zh: "通过插件定义的自定义 Agent".into(),
            desc_en: "custom agent defined by plugin".into(),
        },
    }
}

pub fn agent_meta_for(item: &crate::client::WiringItem) -> AgentMeta {
    let mut base = agent_meta(&item.agent);
    if let Some(n) = item.name.as_deref().filter(|s| !s.trim().is_empty()) {
        base.name = n.to_string();
    }
    if let Some(c) = item.color.as_deref().and_then(parse_hex_color) {
        base.color = c;
    }
    if let Some(g) = item.glyph.as_deref().filter(|s| !s.trim().is_empty()) {
        base.glyph = g.to_string();
    }
    if let Some(d) = item.description.as_deref().filter(|s| !s.trim().is_empty()) {
        base.desc_zh = d.to_string();
        base.desc_en = d.to_string();
    }
    base
}

pub fn mask_key(key: &str) -> String {
    let t = key.trim();
    if t.is_empty() || t.contains("...") {
        return t.to_string();
    }
    let chars: Vec<char> = t.chars().collect();
    if chars.len() <= 8 {
        let head: String = chars.iter().take(2).collect();
        let tail: String = chars.iter().rev().take(2).rev().collect();
        format!("{head}...{tail}")
    } else {
        let head: String = chars.iter().take(4).collect();
        let tail: String = chars.iter().rev().take(4).rev().collect();
        format!("{head}...{tail}")
    }
}

pub fn protocol_label(proto: &str) -> &'static str {
    match proto {
        "openai_chat" => "OpenAI Chat",
        "openai_responses" => "OpenAI Responses",
        "anthropic" => "Anthropic Messages",
        "gemini" => "Google Gemini",
        _ => "OpenAI Chat",
    }
}

pub fn strategy_label(strategy: &str, lang: Lang) -> String {
    match (strategy, lang) {
        ("order", Lang::Zh) => "按顺序".into(),
        ("order", Lang::En) => "Priority order".into(),
        ("rotate", Lang::Zh) => "轮询".into(),
        ("rotate", Lang::En) => "Round-robin".into(),
        ("weight", Lang::Zh) => "按权重".into(),
        ("weight", Lang::En) => "Weighted".into(),
        ("usage", Lang::Zh) => "按用量".into(),
        ("usage", Lang::En) => "Least used".into(),
        (other, _) => other.to_string(),
    }
}

pub fn strategy_desc(strategy: &str, lang: Lang) -> &'static str {
    match (strategy, lang) {
        ("order", Lang::Zh) => "按列表顺序优先使用第一个可用成员；首字节前遇限流或 5xx 自动顺延切换。",
        ("order", Lang::En) => "Tries members in order; fails over before TTFB on 429 or 5xx.",
        ("rotate", Lang::Zh) => "每次请求轮流分配给下一个可用成员，均匀分摊负载。",
        ("rotate", Lang::En) => "Distributes each request to the next available member evenly.",
        ("weight", Lang::Zh) => "按成员权重比例分配流量；冷却中的成员自动排到末尾。",
        ("weight", Lang::En) => "Balances traffic proportionally to member weights.",
        ("usage", Lang::Zh) => "优先选择当前请求量/并发最低的成员，避开繁忙账号。",
        ("usage", Lang::En) => "Picks the member with the lowest usage and active load.",
        (_, Lang::Zh) => "自定义路由策略：由 rquickjs 插件动态排序候选列表。",
        (_, Lang::En) => "Custom routing strategy executed via rquickjs plugin.",
    }
}

pub fn humanize_group(id: &str) -> String {
    id.split(['-', '_'])
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut ch = part.chars();
            match ch.next() {
                Some(f) => format!("{}{}", f.to_ascii_uppercase(), ch.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn format_duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    }
}
