# Sparrow

**中文** | [English](./README_EN.md)

轻量级、低内存占用的 Rust LLM 网关与多 Agent 模型管理工具，灵感来自 [`yetone/magpie`](https://github.com/yetone/magpie)。

> Sparrow 刻意保持极简，仅聚焦核心四项能力（统一网关、账号池反代、路由组故障转移、Agent 自动接入）及双运行时插件兼容，不包含 Library/MCP 路由、Memory、Artifacts、会话聚合、TUI、隐私脱敏、Sync & Backup 或 HTML Page 插件。架构细节见 [DESIGN.md](./DESIGN.md)，贡献与 AI Agent 协作规则见 [AGENTS.md](./AGENTS.md)。

## 核心特性

- **统一 LLM 网关与双向协议转换**：基于 Canonical IR 支持 OpenAI Chat Completions、OpenAI Responses、Anthropic Messages、Gemini API 四大协议双向转换（含 SSE 流式、Tool Calls、Thinking/Reasoning，以及 Anthropic `cache_control` / signature、Responses `encrypted_content`、Gemini `thoughtSignature` 等关键字段透传）。同协议走无损透传快路径。
- **反代与多账号池**：支持标准 API Key、自定义反代上游，以及通过插件接入的订阅账号池，内置冷却与状态管理。
- **路由组与首字节前故障转移**：将多个供应商/模型聚合为 `group/<id>`，内置 `order` / `rotate` / `weight` / `usage` 策略及插件自定义策略；仅在收到**首字节（TTFB）前**遇到连接错误、`408`/`429`/`5xx` 或配额错误时自动切换，流式输出开始后绝不静默切换。
- **保格式、可逆 Agent Wiring**：外科手术式修改本地 Agent 配置文件（JSON/JSONC 保格式编辑、TOML `toml_edit`、DSH/DS-Bot `cordis.patch.yml` 按块保格式编辑），原子写入并保留原文件权限，支持漂移检测与 `disconnect` 一键还原。内置 5 个 Agent，并支持通过 `*.agent.js` 插件定义新 Agent。
- **双运行时插件兼容**：
  - **QuickJS-NG（`rquickjs`）**：同步执行 `*.middleware.js` / `*.gateway.js` / `*.agent.js`，线程池化并带内存与超时保护，无启用插件时不启动线程。
  - **懒加载 Bun Sidecar**：运行 OpenCode v1（`@opencode-ai/plugin`）provider/auth npm 插件；**未启用任何 provider 插件时不启动 Bun（零额外内存）**。
- **三端形态（Daemon 作为唯一真相源）**：
  - `sparrow` CLI（`clap`）：启动 headless 服务、管理供应商/路由/插件、执行 Agent 接入与 Magpie 配置导入。
  - 内嵌 Web UI（Preact + Vite）：通过 `rust-embed` 打进单二进制文件，开箱即用。
  - 原生桌面端（`sparrow-gui`，`gpui` + `gpui-component`）：独立编译解耦，支持本地自动拉起/附着 Daemon 或直连远程服务。
- **轻量容器镜像**：`minimal` 镜像基于 `distroless/static-debian12:nonroot`，当前体积约 **9 MB**（目标 `< 35 MB`）；`full` 镜像内置 `bun` 与 `sidecar/bun-host`。

## 目录结构

| 路径 | 说明 |
|---|---|
| `crates/protocol/` | Canonical IR 与四大协议双向流式编解码（含 `insta` 快照测试） |
| `crates/core/` | 配置 Schema、账号池状态机、路由组调度、Magpie 导入 |
| `crates/wiring/` | 5 个内置 Agent 保格式注入、漂移检测、还原及自定义 Agent 引擎 |
| `crates/plugin-runtime/` | `rquickjs` 插件线程池 + 懒加载 Bun Sidecar 管理器 |
| `crates/server/` | `axum` 网关端点、Management API（TCP + UDS）、内嵌 Web UI |
| `crates/cli/` | `sparrow` 二进制 CLI |
| `crates/gui/` | 独立 `sparrow-gui` 桌面端（不包含在默认 workspace 构建成员中） |
| `web/` | 轻量 Preact + Vite 管理界面源码 |
| `sidecar/bun-host/` | OpenCode v1 插件零依赖 Bun 宿主脚本（`host.js`） |
| `docker/Dockerfile` | 多阶段构建 `minimal` 与 `full` 目标镜像 |

## 快速开始

### 1. 环境准备

项目使用 [mise](https://mise.jdx.dev/) 管理工具链（Rust `1.101`、Bun `1.5`、Node `22`、pnpm）：

```bash
mise install
```

### 2. 构建 Web UI 并启动守护进程

```bash
# 先构建内嵌 Web UI（产物写入 web/dist/）
mise run web-build

# 开发模式启动
mise run serve

# 或构建发布版单二进制
cargo build --release -p sparrow-cli
./target/release/sparrow serve
```

默认监听 `http://127.0.0.1:8787`，首次启动会自动生成配置文件 `~/.config/sparrow/config.toml`（可通过 `--config` 或 `SPARROW_CONFIG` 覆盖）与随机 `admin_token`。

- Web 管理端：浏览器打开 `http://127.0.0.1:8787`
- 查看管理令牌：
  ```bash
  grep admin_token ~/.config/sparrow/config.toml
  ```

### 3. 启动 GPUI 桌面应用（可选）

桌面端独立编译，不影响服务端和容器构建：

```bash
mise run gui
# 或发布版
cargo build --release -p sparrow-gui
./target/release/sparrow-gui
```

桌面端支持**本地模式**（自动附着已运行的 Daemon 或代为拉起 `sparrow serve`，退出时仅关闭自己拉起的子进程）和**远程模式**（填写远程网关 URL + `admin_token`）。

## 配置与网关协议

### 最小配置示例 (`~/.config/sparrow/config.toml`)

```toml
[server]
listen = "127.0.0.1:8787"
admin_token = "sp-admin-..."     # /api/v1/* 管理接口 Bearer Token；首次启动自动生成
api_keys = []                    # 网关客户端鉴权 Key；留空表示不校验客户端 Key
first_byte_timeout_secs = 60
# uds_path = "/run/user/1000/sparrow.sock"  # 可选：本地 UDS 管理接口（0600）

[[providers]]
id = "openai"
protocol = "openai_chat"         # openai_chat | openai_responses | anthropic | gemini
base_url = "https://api.openai.com/v1"
models = ["gpt-4.1", "gpt-4.1-mini"]
account_strategy = "rotate"      # order | rotate | weight | usage | <plugin>/<name>
cooldown_secs = 60
headers = {}
enabled = true

  [[providers.accounts]]
  id = "main"
  api_key = "sk-..."
  weight = 1
  enabled = true

[[groups]]
id = "smart"                     # 暴露为模型名 "group/smart"
strategy = "order"               # order | rotate | weight | usage | <plugin>/<name>
  [[groups.members]]
  provider = "openai"
  model = "gpt-4.1"
  weight = 1

# [[plugins]]
# id = "my-agent"
# path = "/path/to/my-tool.agent.js"
# enabled = true
```

### 网关端点与鉴权

| 协议 | 端点 |
|---|---|
| OpenAI Chat Completions | `POST /v1/chat/completions` |
| OpenAI Responses | `POST /v1/responses` |
| Anthropic Messages | `POST /v1/messages` |
| Gemini API | `POST /v1beta/models/{model}:generateContent` / `:streamGenerateContent` |
| 模型列表 | `GET /v1/models` |

- **客户端鉴权**（当 `api_keys` 非空时）：支持 `Authorization: Bearer <key>`、`x-api-key`、`x-goog-api-key` 或查询参数 `?key=`。
- **模型解析规则**：
  - `group/<id>` → 路由组
  - `<provider>/<model>` → 指定供应商与上游模型
  - `<model>` → 按配置顺序匹配所有包含该模型的已启用供应商

### 管理 CLI 速查

```bash
sparrow status
sparrow provider add openai --protocol openai_chat --base-url https://api.openai.com/v1 --model gpt-4.1 --key sk-...
sparrow group add smart --strategy order --member anthropic/claude-sonnet-4-5 --member openai/gpt-4.1
sparrow models
sparrow route group/smart
sparrow test group/smart
sparrow account list
sparrow account reset openai main
sparrow reload
```

## Agent 自动接入（Agent Wiring）

### 内置支持（5 个）

| Agent ID | 名称 | 默认配置路径 | 格式与说明 |
|---|---|---|---|
| `claude` | Claude Code | `$CLAUDE_CONFIG_DIR/settings.json`（默认 `~/.claude/settings.json`） | JSONC 保格式编辑 |
| `codex` | Codex | `$CODEX_HOME/config.toml`（默认 `~/.codex/config.toml`） | TOML（`toml_edit`）保格式编辑 |
| `opencode` | OpenCode | `$OPENCODE_CONFIG_DIR/opencode.jsonc\|opencode.json\|config.json`（默认 `~/.config/opencode/`） | JSONC 保格式编辑 |
| `dsh` | DeepSeek Harness | `$DSH_HOME/profiles/<profile>/cordis.patch.yml`（默认 `~/.dsh/profiles/desktop/cordis.patch.yml`） | 按顶层 `- id:` 块保格式编辑，同步写入 `.env` 与 `0600` `.credentials.yaml` |
| `ds-bot` | DS Bot | `$DS_BOT_HOME` 或 `locations.json` 的 `dataDir`（默认 `~/.ds-bot/profiles/ds-bot/cordis.patch.yml`） | 同 DSH，兼容桌面端凭证读取 |

```bash
# 查看本机检测到的 Agent 与接入状态（含漂移检测）
sparrow wire status

# 接入到本地或远程/容器网关
sparrow wire connect claude --gateway http://127.0.0.1:8787 --model group/smart
sparrow wire connect codex --gateway https://gw.example.com --key sk-client-...

# 一键还原（依据 ~/.config/sparrow/wiring.json 恢复变更前状态）
sparrow wire disconnect claude
```

### 通过插件定义自定义 Agent（`*.agent.js`）

将单文件 `*.agent.js` / `*.agent.mjs`（或在 `package.json` 中声明 `sparrow.agent` / `magpie.agent`）注册为插件即可新增自定义 Agent。支持两种模式：**声明式字段映射**（`json` / `jsonc` / `toml` / `env`）与**纯字符串转换钩子**（`text` / YAML 等，JS 侧零文件系统访问）：

```js
export const agents = [
  {
    id: "my-json-tool",
    name: "My JSON Tool",
    description: "Custom declarative JSON agent",
    color: "#0ea5e9",
    glyph: "JT",
    configPath: "~/.my-tool/config.json",
    format: "json",
    fields: {
      baseUrl: "endpoint.url",
      apiKey: "endpoint.key",
      model: "defaultModel",
    },
  },
  {
    id: "my-yaml-tool",
    name: "My YAML Tool",
    configPath: "~/.my-tool/config.yml",
    format: "text",
    connect(current, opts) {
      const marker = "sparrow_url: " + opts.baseUrl;
      return { content: current + marker + "\n", expectedText: marker };
    },
    disconnect(current, previous) {
      return previous ?? current;
    },
    check(current, state) {
      return current.includes(state.expectedText) ? [] : ["sparrow_url missing"];
    },
  },
];
```

注册并接入：

```bash
sparrow plugin add /path/to/my-tools.agent.js
sparrow wire status
sparrow wire connect my-json-tool --model group/smart
```

## 插件与 Magpie 迁移

### 插件管理

- **QuickJS-NG 插件**（`*.middleware.js` / `*.gateway.js` / `*.agent.js`）：支持 `onRequest` / `onAccount` / `onProvider` / `onEvent` / `onResponse` / `onUsage`、自定义路由策略 `strategies` 以及自定义 `agents`。
- **OpenCode Provider 插件（懒加载 Bun Sidecar）**：当启用 `@opencode-ai/plugin` npm 插件时，通过 `sidecar/bun-host/host.js` 提供订阅账号发现、多账号凭证（`0600` `plugin-auth.json`）与流式请求转发。未启用时不会启动 Bun 进程。

```bash
sparrow plugin list
sparrow plugin add /path/to/custom.middleware.js --option flag=true
sparrow plugin strategies
sparrow plugin sidecar                 # 仅查询状态，不会拉起 Bun
sparrow plugin providers --sync        # 懒加载发现并同步 OpenCode providers
sparrow plugin auth <provider> --key <api-key> --account default
```

### 从 Magpie 导入配置

```bash
sparrow import magpie --providers ~/.config/magpie/providers.json --plugins ~/.config/magpie/plugins.json --dry-run
sparrow import magpie --providers ~/.config/magpie/providers.json --plugins ~/.config/magpie/plugins.json
```

支持转换 `providers.json`（含多账号池、路由策略、路由组）及 `plugins.json` 中的本地插件条目。

## 部署

### 容器部署（Podman / Docker）

```bash
# minimal（约 9 MB，含网关 + 内嵌 Web UI + rquickjs）
mise run docker-minimal
podman run -d --name sparrow -p 8787:8787 -v sparrow-data:/data localhost/sparrow:minimal

# full（在 minimal 基础上包含 bun 与 sidecar/bun-host）
mise run docker-full
podman run -d --name sparrow -p 8787:8787 -v sparrow-data:/data localhost/sparrow:full
```

常用环境变量：`SPARROW_CONFIG`（默认 `/data/config.toml`）、`SPARROW_LISTEN`（默认 `0.0.0.0:8787`）、`SPARROW_BUN_HOST`（`full` 镜像已默认设为 `/usr/local/share/sparrow/bun-host/host.js`）、`RUST_LOG`。

### Linux 本机 `systemd --user` 部署

构建并将 `target/release/sparrow` 安装至 `~/.local/bin/sparrow`（如需 OpenCode 插件，同时复制 `sidecar/bun-host/host.js` 到 `~/.local/share/sparrow/bun-host/host.js`），创建 `~/.config/systemd/user/sparrow.service`：

```ini
[Unit]
Description=Sparrow LLM Gateway
After=network-online.target

[Service]
ExecStart=%h/.local/bin/sparrow serve
Environment=SPARROW_BUN_HOST=%h/.local/share/sparrow/bun-host/host.js
Restart=on-failure

[Install]
WantedBy=default.target
```

启用并启动：

```bash
systemctl --user daemon-reload
systemctl --user enable --now sparrow.service
```

## 开发常用命令

| 命令 | 说明 |
|---|---|
| `mise run web-build` | 构建 Preact Web UI 至 `web/dist/` |
| `mise run check` | `cargo check --workspace --exclude sparrow-gui` |
| `mise run test` | `cargo test --workspace --exclude sparrow-gui` |
| `mise run lint` | `cargo clippy --workspace --exclude sparrow-gui --all-targets -- -D warnings` |
| `mise run serve` | 开发模式启动 `sparrow serve` |
| `mise run check-gui` | 检查 GPUI 桌面端编译 |
| `mise run gui` | 启动 GPUI 桌面端 |
| `mise run docker-minimal` | 构建 `localhost/sparrow:minimal` 镜像 |
| `mise run docker-full` | 构建 `localhost/sparrow:full` 镜像 |

## 许可证

MIT
