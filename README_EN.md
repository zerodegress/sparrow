# Sparrow

**English** | [中文](./README.md)

A lightweight, low-memory Rust LLM gateway and multi-agent model manager inspired by [`yetone/magpie`](https://github.com/yetone/magpie).

> Sparrow is deliberately minimal, focusing strictly on four core capabilities (unified gateway, multi-account reverse proxy, routing groups with failover, and agent wiring) plus dual-runtime plugin compatibility. It does **not** include Library/MCP routing, Memory, Artifacts, Sessions aggregation, TUI, local NER privacy masking, Sync & Backup, or HTML Page plugins. See [DESIGN.md](./DESIGN.md) for architecture details and [AGENTS.md](./AGENTS.md) for contribution and AI agent engineering rules.

## Key Features

- **Unified LLM Gateway & Bidirectional Protocol Conversion**: Translates between OpenAI Chat Completions, OpenAI Responses, Anthropic Messages, and Gemini API via a single Canonical IR (including SSE streaming, tool calls, reasoning/thinking blocks, and vendor extension passthrough such as Anthropic `cache_control` / signature, Responses `encrypted_content`, and Gemini `thoughtSignature`). Same-protocol requests take a lossless passthrough fast path.
- **Reverse Proxy & Multi-Account Pools**: Supports standard API keys, custom relay upstreams, and plugin-backed subscription account pools with cooldown and runtime state management.
- **Routing Groups & Pre-TTFB Failover**: Aggregates providers/models as `group/<id>` with built-in `order` / `rotate` / `weight` / `usage` strategies plus plugin-defined custom strategies. Failover occurs **only before the first body byte (TTFB)** on connection failures, `408`/`429`/`5xx`, or quota errors; once streaming starts, upstream errors are never silently switched.
- **Format-Preserving, Reversible Agent Wiring**: Surgically updates local agent configuration files (format-preserving JSON/JSONC editor, `toml_edit` for TOML, verbatim `- id:` block editing for DSH/DS-Bot `cordis.patch.yml`) using atomic writes that preserve file permissions, with drift detection and one-click `disconnect` restore. Ships with 5 built-in agents and supports plugin-defined custom agents via `*.agent.js`.
- **Dual-Runtime Plugin Compatibility**:
  - **QuickJS-NG (`rquickjs`)**: Runs synchronous `*.middleware.js` / `*.gateway.js` / `*.agent.js` on a pooled worker thread pool with memory, stack, and timeout limits. Spawns zero threads when no JS plugins are enabled.
  - **Lazy Bun Sidecar**: Hosts OpenCode v1 (`@opencode-ai/plugin`) provider/auth npm plugins. **Bun is never spawned when no provider plugin is enabled (zero idle memory overhead).**
- **Three Thin Clients (Daemon as Single Source of Truth)**:
  - `sparrow` CLI (`clap`): Runs the headless daemon, manages providers/groups/plugins, wires agents, and imports Magpie configs.
  - Embedded Web UI (Preact + Vite): Bundled into the single binary via `rust-embed`.
  - Native Desktop App (`sparrow-gui`, `gpui` + `gpui-component`): Strictly decoupled from server/container builds; supports local daemon auto-start/attach and remote server connections.
- **Minimal Container Images**: The `minimal` image is built on `distroless/static-debian12:nonroot` (~**9 MB**, budget `< 35 MB`); the `full` image adds `bun` and `sidecar/bun-host`.

## Repository Layout

| Path | Description |
|---|---|
| `crates/protocol/` | Canonical IR and bidirectional streaming codecs for 4 protocols (with `insta` snapshots) |
| `crates/core/` | Config schema, account pool state machine, routing groups, Magpie import |
| `crates/wiring/` | 5 built-in format-preserving agent adapters, drift detection, restore, and custom agent engine |
| `crates/plugin-runtime/` | Pooled `rquickjs` runtime + lazy Bun sidecar manager |
| `crates/server/` | `axum` gateway endpoints, Management API (TCP + UDS), embedded Web UI |
| `crates/cli/` | `sparrow` binary CLI |
| `crates/gui/` | Standalone `sparrow-gui` desktop client (excluded from default workspace members) |
| `web/` | Lightweight Preact + Vite Web UI source |
| `sidecar/bun-host/` | Zero-dependency OpenCode v1 plugin Bun host script (`host.js`) |
| `docker/Dockerfile` | Multi-stage builds for `minimal` and `full` targets |

## Quick Start

### 1. Prerequisites

Toolchains are managed via [mise](https://mise.jdx.dev/) (Rust `1.101`, Bun `1.5`, Node `22`, pnpm):

```bash
mise install
```

### 2. Build Web UI & Start the Daemon

```bash
# Build embedded Web UI assets into web/dist/
mise run web-build

# Run in development mode
mise run serve

# Or build a single release binary
cargo build --release -p sparrow-cli
./target/release/sparrow serve
```

By default Sparrow listens on `http://127.0.0.1:8787` and creates `~/.config/sparrow/config.toml` (override with `--config` or `SPARROW_CONFIG`) with an auto-generated `admin_token` on first run.

- Web UI: open `http://127.0.0.1:8787`
- View the admin token:
  ```bash
  grep admin_token ~/.config/sparrow/config.toml
  ```

### 3. Launch the GPUI Desktop App (Optional)

The desktop client builds independently and does not affect server or container builds:

```bash
mise run gui
# Or release build
cargo build --release -p sparrow-gui
./target/release/sparrow-gui
```

It supports both **Local mode** (auto-attaches to a running daemon or spawns `sparrow serve`, cleanly terminating only child processes it started) and **Remote mode** (connects to any gateway URL + `admin_token`).

## Configuration & Gateway Protocols

### Minimal Config Example (`~/.config/sparrow/config.toml`)

```toml
[server]
listen = "127.0.0.1:8787"
admin_token = "sp-admin-..."     # Bearer token for /api/v1/*; auto-generated on first run
api_keys = []                    # Gateway client keys; empty = no client auth
first_byte_timeout_secs = 60
# uds_path = "/run/user/1000/sparrow.sock"  # Optional local UDS Management API (0600)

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
id = "smart"                     # Exposed as model "group/smart"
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

### Gateway Endpoints & Authentication

| Protocol | Endpoint |
|---|---|
| OpenAI Chat Completions | `POST /v1/chat/completions` |
| OpenAI Responses | `POST /v1/responses` |
| Anthropic Messages | `POST /v1/messages` |
| Gemini API | `POST /v1beta/models/{model}:generateContent` / `:streamGenerateContent` |
| Model List | `GET /v1/models` |

- **Client auth** (when `api_keys` is non-empty): accepts `Authorization: Bearer <key>`, `x-api-key`, `x-goog-api-key`, or `?key=`.
- **Model resolution**:
  - `group/<id>` → routing group
  - `<provider>/<model>` → direct provider and upstream model
  - `<model>` → every enabled provider listing that model, in config order

### CLI Quick Reference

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

## Agent Wiring

### Built-in Agents (5)

| Agent ID | Name | Default Config Path | Format & Notes |
|---|---|---|---|
| `claude` | Claude Code | `$CLAUDE_CONFIG_DIR/settings.json` (default `~/.claude/settings.json`) | Format-preserving JSONC editor |
| `codex` | Codex | `$CODEX_HOME/config.toml` (default `~/.codex/config.toml`) | Format-preserving TOML (`toml_edit`) |
| `opencode` | OpenCode | `$OPENCODE_CONFIG_DIR/opencode.jsonc\|opencode.json\|config.json` (default `~/.config/opencode/`) | Format-preserving JSONC editor |
| `dsh` | DeepSeek Harness | `$DSH_HOME/profiles/<profile>/cordis.patch.yml` (default `~/.dsh/profiles/desktop/cordis.patch.yml`) | Verbatim top-level `- id:` YAML block editor; syncs `.env` and `0600` `.credentials.yaml` |
| `ds-bot` | DS Bot | `$DS_BOT_HOME` or `dataDir` from `locations.json` (default `~/.ds-bot/profiles/ds-bot/cordis.patch.yml`) | Same as DSH, compatible with desktop credential loading |

```bash
# Inspect detected agents and wiring status (including drift)
sparrow wire status

# Connect to a local or remote/container gateway
sparrow wire connect claude --gateway http://127.0.0.1:8787 --model group/smart
sparrow wire connect codex --gateway https://gw.example.com --key sk-client-...

# Restore original config from ~/.config/sparrow/wiring.json
sparrow wire disconnect claude
```

### Custom Agents via Plugins (`*.agent.js`)

Register a single-file `*.agent.js` / `*.agent.mjs` (or a directory with `package.json` `sparrow.agent` / `magpie.agent`) to define new agents. Both **declarative field mappings** (`json` / `jsonc` / `toml` / `env`) and **pure-string JS hooks** (`text` / YAML, with zero filesystem access) are supported:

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

Register and wire:

```bash
sparrow plugin add /path/to/my-tools.agent.js
sparrow wire status
sparrow wire connect my-json-tool --model group/smart
```

## Plugins & Magpie Migration

### Plugin Management

- **QuickJS-NG plugins** (`*.middleware.js` / `*.gateway.js` / `*.agent.js`): Support `onRequest` / `onAccount` / `onProvider` / `onEvent` / `onResponse` / `onUsage`, custom routing `strategies`, and custom `agents`.
- **OpenCode provider plugins (lazy Bun sidecar)**: When an `@opencode-ai/plugin` npm package is enabled, `sidecar/bun-host/host.js` provides provider discovery, multi-account credentials (`0600` `plugin-auth.json`), and streaming fetch proxying. Bun is never spawned when no provider plugin is enabled.

```bash
sparrow plugin list
sparrow plugin add /path/to/custom.middleware.js --option flag=true
sparrow plugin strategies
sparrow plugin sidecar                 # Non-spawning status check
sparrow plugin providers --sync        # Lazily discover and sync OpenCode providers
sparrow plugin auth <provider> --key <api-key> --account default
```

### Importing from Magpie

```bash
sparrow import magpie --providers ~/.config/magpie/providers.json --plugins ~/.config/magpie/plugins.json --dry-run
sparrow import magpie --providers ~/.config/magpie/providers.json --plugins ~/.config/magpie/plugins.json
```

Converts `providers.json` (including multi-account pools, routing strategies, and groups) and local plugin entries from `plugins.json`.

## Deployment

### Containers (Podman / Docker)

```bash
# minimal (~9 MB: gateway + embedded Web UI + rquickjs)
mise run docker-minimal
podman run -d --name sparrow -p 8787:8787 -v sparrow-data:/data localhost/sparrow:minimal

# full (minimal + bun and sidecar/bun-host)
mise run docker-full
podman run -d --name sparrow -p 8787:8787 -v sparrow-data:/data localhost/sparrow:full
```

Environment variables: `SPARROW_CONFIG` (default `/data/config.toml`), `SPARROW_LISTEN` (default `0.0.0.0:8787`), `SPARROW_BUN_HOST` (set to `/usr/local/share/sparrow/bun-host/host.js` in `full`), and `RUST_LOG`.

### Linux `systemd --user` Service

Install `target/release/sparrow` to `~/.local/bin/sparrow` (and optionally copy `sidecar/bun-host/host.js` to `~/.local/share/sparrow/bun-host/host.js` for OpenCode plugins), then create `~/.config/systemd/user/sparrow.service`:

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

Enable and start:

```bash
systemctl --user daemon-reload
systemctl --user enable --now sparrow.service
```

## Development Tasks

| Command | Description |
|---|---|
| `mise run web-build` | Build Preact Web UI into `web/dist/` |
| `mise run check` | `cargo check --workspace --exclude sparrow-gui` |
| `mise run test` | `cargo test --workspace --exclude sparrow-gui` |
| `mise run lint` | `cargo clippy --workspace --exclude sparrow-gui --all-targets -- -D warnings` |
| `mise run serve` | Run `sparrow serve` in dev mode |
| `mise run check-gui` | Check `sparrow-gui` compilation |
| `mise run gui` | Launch `sparrow-gui` |
| `mise run docker-minimal` | Build `localhost/sparrow:minimal` image |
| `mise run docker-full` | Build `localhost/sparrow:full` image |

## License

[MIT](./LICENSE)
