export type ProtocolKind = "openai_chat" | "openai_responses" | "anthropic" | "gemini";
export type PresetCategory = "provider" | "relay" | "local";

export interface ProviderPreset {
  id: string;
  name: string;
  host: string;
  category: PresetCategory;
  protocol: ProtocolKind;
  base_url: string;
  default_models: string[];
  color: string;
  glyph: string;
  requires_key: boolean;
  note_zh?: string;
  note_en?: string;
}

export const PROVIDER_PRESETS: ProviderPreset[] = [
  // Direct providers
  {
    id: "anthropic",
    name: "Anthropic",
    host: "api.anthropic.com",
    category: "provider",
    protocol: "anthropic",
    base_url: "https://api.anthropic.com",
    default_models: ["claude-sonnet-4-5", "claude-opus-4-5", "claude-haiku-4-5"],
    color: "#d97757",
    glyph: "A",
    requires_key: true,
  },
  {
    id: "openai",
    name: "OpenAI",
    host: "api.openai.com",
    category: "provider",
    protocol: "openai_responses",
    base_url: "https://api.openai.com/v1",
    default_models: ["gpt-5", "gpt-4.1", "gpt-4.1-mini"],
    color: "#10a37f",
    glyph: "O",
    requires_key: true,
  },
  {
    id: "gemini",
    name: "Google Gemini",
    host: "generativelanguage.googleapis.com",
    category: "provider",
    protocol: "gemini",
    base_url: "https://generativelanguage.googleapis.com",
    default_models: ["gemini-2.5-pro", "gemini-2.5-flash"],
    color: "#4285f4",
    glyph: "G",
    requires_key: true,
    note_zh: "Gemini Developer API",
    note_en: "Gemini Developer API",
  },
  {
    id: "deepseek",
    name: "DeepSeek",
    host: "api.deepseek.com",
    category: "provider",
    protocol: "openai_chat",
    base_url: "https://api.deepseek.com/v1",
    default_models: ["deepseek-chat", "deepseek-reasoner"],
    color: "#4d6bfe",
    glyph: "D",
    requires_key: true,
  },
  {
    id: "kimi",
    name: "Kimi",
    host: "api.moonshot.ai",
    category: "provider",
    protocol: "openai_chat",
    base_url: "https://api.moonshot.ai/v1",
    default_models: ["kimi-k2-0711-preview", "moonshot-v1-128k"],
    color: "#52525b",
    glyph: "K",
    requires_key: true,
  },
  {
    id: "zhipu",
    name: "Zhipu GLM",
    host: "open.bigmodel.cn",
    category: "provider",
    protocol: "openai_chat",
    base_url: "https://open.bigmodel.cn/api/paas/v4",
    default_models: ["glm-4.5", "glm-4.5-air"],
    color: "#3859ff",
    glyph: "Z",
    requires_key: true,
  },
  {
    id: "qwen",
    name: "Qwen",
    host: "dashscope.aliyuncs.com",
    category: "provider",
    protocol: "openai_chat",
    base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
    default_models: ["qwen3-coder-plus", "qwen-max"],
    color: "#6b5ce7",
    glyph: "Q",
    requires_key: true,
  },
  {
    id: "minimax",
    name: "MiniMax",
    host: "api.minimax.io",
    category: "provider",
    protocol: "openai_chat",
    base_url: "https://api.minimax.io/v1",
    default_models: ["MiniMax-M1", "MiniMax-Text-01"],
    color: "#e2476a",
    glyph: "M",
    requires_key: true,
  },
  {
    id: "xai",
    name: "xAI",
    host: "api.x.ai",
    category: "provider",
    protocol: "openai_chat",
    base_url: "https://api.x.ai/v1",
    default_models: ["grok-4", "grok-3-mini"],
    color: "#3f3f46",
    glyph: "X",
    requires_key: true,
  },
  {
    id: "groq",
    name: "Groq",
    host: "api.groq.com",
    category: "provider",
    protocol: "openai_chat",
    base_url: "https://api.groq.com/openai/v1",
    default_models: ["llama-3.3-70b-versatile", "qwen-qwq-32b"],
    color: "#f55036",
    glyph: "g",
    requires_key: true,
  },
  {
    id: "mistral",
    name: "Mistral",
    host: "api.mistral.ai",
    category: "provider",
    protocol: "openai_chat",
    base_url: "https://api.mistral.ai/v1",
    default_models: ["mistral-large-latest", "codestral-latest"],
    color: "#f59e0b",
    glyph: "m",
    requires_key: true,
  },

  // Relays
  {
    id: "openrouter",
    name: "OpenRouter",
    host: "openrouter.ai",
    category: "relay",
    protocol: "openai_chat",
    base_url: "https://openrouter.ai/api/v1",
    default_models: ["anthropic/claude-sonnet-4.5", "openai/gpt-5", "google/gemini-2.5-pro"],
    color: "#6366f1",
    glyph: "R",
    requires_key: true,
  },
  {
    id: "siliconflow",
    name: "SiliconFlow",
    host: "api.siliconflow.cn",
    category: "relay",
    protocol: "openai_chat",
    base_url: "https://api.siliconflow.cn/v1",
    default_models: ["deepseek-ai/DeepSeek-V3", "Qwen/Qwen3-Coder-480B-A35B-Instruct"],
    color: "#7c3aed",
    glyph: "S",
    requires_key: true,
  },
  {
    id: "aihubmix",
    name: "AiHubMix",
    host: "aihubmix.com",
    category: "relay",
    protocol: "openai_chat",
    base_url: "https://aihubmix.com/v1",
    default_models: ["claude-sonnet-4-5", "gpt-4.1", "gemini-2.5-pro"],
    color: "#2563eb",
    glyph: "H",
    requires_key: true,
  },
  {
    id: "302ai",
    name: "302.AI",
    host: "api.302.ai",
    category: "relay",
    protocol: "openai_chat",
    base_url: "https://api.302.ai/v1",
    default_models: ["claude-sonnet-4-5", "gpt-4.1"],
    color: "#8b5cf6",
    glyph: "3",
    requires_key: true,
  },

  // Local / Custom
  {
    id: "ollama",
    name: "Ollama",
    host: "localhost:11434",
    category: "local",
    protocol: "openai_chat",
    base_url: "http://127.0.0.1:11434/v1",
    default_models: ["qwen3-coder", "llama3.3"],
    color: "#64748b",
    glyph: "L",
    requires_key: false,
    note_zh: "本机模型服务",
    note_en: "your local models",
  },
  {
    id: "lmstudio",
    name: "LM Studio",
    host: "localhost:1234",
    category: "local",
    protocol: "openai_chat",
    base_url: "http://127.0.0.1:1234/v1",
    default_models: ["local-model"],
    color: "#475569",
    glyph: "M",
    requires_key: false,
    note_zh: "本机端口 :1234",
    note_en: "local server on :1234",
  },
  {
    id: "custom",
    name: "自定义",
    host: "任意兼容的 URL",
    category: "local",
    protocol: "openai_chat",
    base_url: "https://",
    default_models: [],
    color: "#52525b",
    glyph: "+",
    requires_key: true,
    note_zh: "任意兼容的 URL",
    note_en: "any compatible URL",
  },
];

export interface ProviderMeta {
  name: string;
  host: string;
  color: string;
  glyph: string;
}

export function extractHost(url: string): string {
  if (!url) return "";
  try {
    return new URL(url).host;
  } catch {
    return url.replace(/^https?:\/\//, "").split("/")[0] || url;
  }
}

export function lookupProviderMeta(id: string, baseUrl = ""): ProviderMeta {
  const lower = id.toLowerCase();
  const host = extractHost(baseUrl);
  const preset = PROVIDER_PRESETS.find(
    (p) =>
      p.id !== "custom" &&
      (lower === p.id || lower.startsWith(`${p.id}-`) || lower.startsWith(`${p.id}_`) || (host && host.includes(p.host))),
  );
  if (preset) {
    return {
      name: preset.id === lower ? preset.name : id,
      host: host || preset.host,
      color: preset.color,
      glyph: preset.glyph,
    };
  }
  const palette = ["#4f46e5", "#0891b2", "#059669", "#d97706", "#db2777", "#7c3aed", "#64748b"];
  let hash = 0;
  for (let i = 0; i < id.length; i++) hash = (hash * 31 + id.charCodeAt(i)) | 0;
  return {
    name: id,
    host: host || "custom",
    color: palette[Math.abs(hash) % palette.length],
    glyph: (id[0] || "?").toUpperCase(),
  };
}

export interface AgentMeta {
  id: string;
  name: string;
  color: string;
  glyph: string;
  desc_zh: string;
  desc_en: string;
}

const AGENTS: Record<string, AgentMeta> = {
  claude: {
    id: "claude",
    name: "Claude Code",
    color: "#d97757",
    glyph: "C",
    desc_zh: "在 /model 里切换 opus · sonnet · haiku 档位",
    desc_en: "switch the opus · sonnet · haiku tiers in /model",
  },
  codex: {
    id: "codex",
    name: "Codex",
    color: "#3b82f6",
    glyph: ">_",
    desc_zh: "写入 Codex 配置并出现在 /model 列表里",
    desc_en: "models in Codex's /model",
  },
  opencode: {
    id: "opencode",
    name: "OpenCode",
    color: "#52525b",
    glyph: "OC",
    desc_zh: "写入 OpenCode 配置并出现在 /models 列表里",
    desc_en: "models in OpenCode's /models",
  },
  dsh: {
    id: "dsh",
    name: "DeepSeek Harness",
    color: "#4d6bfe",
    glyph: "DH",
    desc_zh: "写入 cordis.patch.yml · 支持 DSH CLI 与桌面端",
    desc_en: "writes cordis.patch.yml for DSH CLI & Desktop",
  },
  "ds-bot": {
    id: "ds-bot",
    name: "DS Bot",
    color: "#2563eb",
    glyph: "DB",
    desc_zh: "写入 DS-Bot 的 cordis.patch.yml · 新建 Bot 默认使用",
    desc_en: "writes DS-Bot cordis.patch.yml for new Bots",
  },
};

export function agentMeta(
  id: string,
  extra?: { name?: string; description?: string; color?: string; glyph?: string },
): AgentMeta {
  const raw = id.toLowerCase();
  const key =
    raw === "claude-code" || raw === "cc"
      ? "claude"
      : raw === "deepseek-harness"
        ? "dsh"
        : raw === "dsbot" || raw === "deepseek-bot"
          ? "ds-bot"
          : raw;
  const builtin = AGENTS[key];
  if (builtin) return builtin;
  return {
    id,
    name: extra?.name || id,
    color: extra?.color || "#64748b",
    glyph: extra?.glyph || (id.slice(0, 2) || "A").toUpperCase(),
    desc_zh: extra?.description || "通过插件定义的自定义 Agent",
    desc_en: extra?.description || "custom agent defined by plugin",
  };
}

export function maskKey(key: string): string {
  const trimmed = (key || "").trim();
  if (!trimmed) return "";
  if (trimmed.includes("...")) return trimmed;
  if (trimmed.length <= 8) return `${trimmed.slice(0, 2)}...${trimmed.slice(-2)}`;
  return `${trimmed.slice(0, 4)}...${trimmed.slice(-4)}`;
}

export function formatDuration(secs: number): string {
  if (!secs || secs < 60) return `${secs || 0}s`;
  const m = Math.floor(secs / 60);
  if (m < 60) return `${m}m ${secs % 60}s`;
  const h = Math.floor(m / 60);
  return `${h}h ${m % 60}m`;
}

export function humanizeGroupId(id: string): string {
  return id
    .replace(/[-_]+/g, " ")
    .replace(/\b\w/g, (c) => c.toUpperCase());
}
