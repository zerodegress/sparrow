# Sparrow — Design

A minimal Rust LLM gateway + agent model wiring tool, inspired by `yetone/magpie`.
The **daemon is the single source of truth**; CLI, Web UI and GPUI are thin clients of
one Management API.

## 1. Workspace

| crate | role | deps on GPUI |
|---|---|---|
| `sparrow-protocol` | Canonical IR + 4 protocol codecs (request/response/stream) | no |
| `sparrow-core` | config schema, account pool state machine, routing groups | no |
| `sparrow-server` | axum gateway endpoints + Management API (TCP + UDS) + embedded Web UI | no |
| `sparrow-cli` | `sparrow` binary: `serve` + management client + wiring + import | no |
| `sparrow-wiring` | format-preserving agent config injection (Claude Code, Codex, OpenCode) | no |
| `sparrow-plugin-runtime` | pooled QuickJS-NG (`rquickjs`) middleware + lazy Bun sidecar | no |
| `sparrow-gui` | gpui desktop thin client (`gpui` + `gpui-component`) | yes (excluded from server/container builds) |

## 2. Configuration schema (`~/.config/sparrow/config.toml`, override with `--config` / `SPARROW_CONFIG`)

```toml
[server]
listen = "127.0.0.1:8787"
admin_token = "sp-admin-..."     # Bearer token for /api/v1/*; auto-generated on first run
api_keys = []                    # gateway client keys; empty = no client auth
first_byte_timeout_secs = 60

[[providers]]
id = "openai"
protocol = "openai_chat"         # openai_chat | openai_responses | anthropic | gemini
base_url = "https://api.openai.com/v1"
models = ["gpt-4.1", "gpt-4.1-mini"]
account_strategy = "rotate"      # order | rotate | weight | usage
cooldown_secs = 60
headers = { }                    # extra upstream headers
enabled = true

  [[providers.accounts]]
  id = "main"
  api_key = "sk-..."
  weight = 1
  enabled = true

[[groups]]
id = "smart"                     # exposed as model "group/smart"
strategy = "order"               # order | rotate | weight | usage
  [[groups.members]]
  provider = "anthropic"
  model = "claude-sonnet-4-5"
  weight = 1
```

Base URL conventions (path appended by sparrow):
`openai_chat` → `{base}/chat/completions`, `openai_responses` → `{base}/responses`,
`anthropic` → `{base}/messages` (base = `https://api.anthropic.com/v1`),
`gemini` → `{base}/models/{model}:generateContent|streamGenerateContent?alt=sse`
(base = `https://generativelanguage.googleapis.com/v1beta`).

Model resolution: `group/<id>` → routing group; `<provider>/<model>` → direct;
bare `<model>` → every enabled provider listing that model (in config order).

## 3. Canonical IR (`sparrow-protocol::ir`)

```rust
CanonicalRequest { model, system: Vec<Part>, messages: Vec<Message>, tools: Vec<Tool>,
  tool_choice: Option<ToolChoice>, max_tokens, temperature, top_p, stop: Vec<String>,
  reasoning: Option<Reasoning{effort, budget_tokens}>, stream, extra: Map }
Message { role: User|Assistant, content: Vec<Part> }        // tool results live in User msgs
Part = Text{text, cache_control?, signature?}
     | Image{source: Base64{media_type,data} | Url{url}, cache_control?}
     | Thinking{text, signature?}                 // Anthropic signature / Responses encrypted_content / Gemini thoughtSignature
     | RedactedThinking{data}
     | ToolCall{id, name, arguments: String(JSON), signature?}   // Gemini thoughtSignature on functionCall
     | ToolResult{call_id, content: String, is_error}
CanonicalResponse { id, model, content: Vec<Part>, stop_reason, usage }
Usage { input_tokens (incl. cache), output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens }

StreamEvent = Start{id, model}
            | BlockStart{index, block: Text|Thinking|RedactedThinking{data}|ToolCall{id,name}}
            | Delta{index, delta: Text|Thinking|Signature|ToolArgs}
            | BlockStop{index} | Usage(Usage) | Stop{reason} | Error{message}
```

Every protocol implements `decode_request / encode_request / decode_response /
encode_response` plus a stateful `StreamDecoder` (SSE → events) and `StreamEncoder`
(events → SSE). No pairwise translators. Decoders guarantee a well-formed sequence
(`Start`, balanced blocks, `Usage*`, `Stop`). `Accumulator` folds events into a
`CanonicalResponse`; `response_to_events` does the reverse, so non-stream ↔ stream
bridging is free.

**Same-protocol fast path:** if inbound protocol == provider protocol the raw body is
forwarded with only `model` rewritten (lossless passthrough of every vendor field).

Signatures crossing vendors: encoders drop thinking blocks they cannot validate
(Anthropic: thinking without signature; OpenAI Chat: all thinking in requests).

## 4. Routing & failover

`Router::candidates(model)` → ordered `Vec<Candidate{provider, account, upstream_model}>`.
Group strategy orders members (`order` = config order, `rotate` = round-robin start,
`weight` = weighted random first pick, `usage` = fewest in-flight/requests); each member
expands to its provider's accounts ordered by `account_strategy`. Accounts in cooldown
are moved to the tail (still usable as a last resort).

Failover: try candidates in sequence. A candidate fails over when — **before the first
body byte is received** — the connection fails, status is 429/5xx/408, or body signals
quota. On failure the account gets `cooldown_secs` (429 honours `retry-after`). Once the
first byte has been forwarded downstream, errors are surfaced in-stream (protocol error
event); **no silent switching**. Client 4xx (other than 408/429) are returned as-is.

## 5. Management API (Bearer `admin_token`, JSON)

| method | path | |
|---|---|---|
| GET | `/api/v1/status` | version, uptime, counters |
| GET/POST | `/api/v1/providers` | list / create |
| GET/PUT/DELETE | `/api/v1/providers/{id}` | |
| GET/POST | `/api/v1/groups` | |
| GET/PUT/DELETE | `/api/v1/groups/{id}` | |
| GET/POST | `/api/v1/plugins` | list runtime status / register plugin |
| PUT/DELETE | `/api/v1/plugins/{id}` | update / remove plugin |
| GET | `/api/v1/strategies` | active custom routing strategies (`<plugin>/<name>`) |
| GET | `/api/v1/accounts` | runtime state (cooldown, failures, in-flight) |
| POST | `/api/v1/accounts/{provider}/{account}/reset` | clear cooldown |
| GET | `/api/v1/models` | resolvable model names |
| POST | `/api/v1/config/reload` | re-read config file |
| GET | `/api/v1/sidecar` | Bun sidecar status (non-spawning) |
| POST | `/api/v1/sidecar/providers` | lazily discover (and optionally sync) OpenCode providers |
| POST | `/api/v1/sidecar/auth/apikey` | save API key credential in `plugin-auth.json` |
| POST | `/api/v1/sidecar/auth/authorize` | start OAuth/API authorization flow |
| POST | `/api/v1/sidecar/auth/callback` | complete OAuth callback |
| DELETE | `/api/v1/sidecar/auth/{provider}/{account}` | remove stored plugin credential |
| GET | `/api/v1/wiring` | Claude Code / Codex / OpenCode wiring status & drift |
| POST | `/api/v1/wiring/{agent}/connect` | wire agent to local or remote gateway |
| POST | `/api/v1/wiring/{agent}/disconnect` | restore agent config from manifest |
| POST | `/api/v1/test` | probe connectivity to a model or routing group |
| GET | `/api/v1/events` | SSE stream of request/account events |

Mutations are persisted atomically (tmp + rename). Secrets are masked in GET output.
Optional Unix Domain Socket listener via `server.uds_path` / `--uds` (`0600`, removed on shutdown).
Embedded Preact + Vite Web UI served via `rust-embed` on `/` (API/gateway paths never fall back to `index.html`).

Gateway endpoints: `POST /v1/chat/completions`, `POST /v1/responses`,
`POST /v1/messages`, `POST /v1beta/models/{model}:{generateContent|streamGenerateContent}`,
`GET /v1/models`. Client key via `Authorization: Bearer`, `x-api-key`,
`x-goog-api-key` or `?key=`.

## 6. Sidecar IPC (M3)

`sidecar/bun-host/host.js` runs OpenCode v1 (`@opencode-ai/plugin`) provider/auth plugins
under Bun via newline-delimited JSON-RPC 2.0 over stdio (default) or Unix Domain Socket
(`--socket <path>`):

- `ping`, `init{plugins, dataDir, authFile}`, `provider.list`, `auth.setApiKey`,
  `auth.authorize`, `auth.callback`, `auth.remove`, `fetch` (streaming `event:"head"` +
  base64 `event:"chunk"` frames up to 64 KiB + final `result`/`error`), `abort{id}`.
- Account isolation via `AsyncLocalStorage` (`<provider>` or `<provider>#<slot>` in
  `plugin-auth.json`, mode `0600`).
- **Lazy invariant**: Bun is never spawned when no provider plugin is enabled, during
  `reload()`, or on `GET /api/v1/sidecar`. Disabling or removing the last provider plugin
  immediately shuts down the Bun process.
- Container images: `minimal` (distroless static + embedded Web UI + `rquickjs`, < 35 MB)
  and `full` (`oven/bun:1-alpine` + static `sparrow` + `sidecar/bun-host`).

## 7. Plugins & wiring (M2)

- **Config `[[plugins]]`**: `{ id, path, enabled = true, options = {} }`.
- **Middleware (`sparrow-plugin-runtime`)**:
  - Discovery: direct `*.middleware.{js,mjs}` / `*.gateway.{js,mjs}` file or directory with `package.json` `magpie.middleware` / `magpie.gateway`.
  - Execution: pooled dedicated-thread QuickJS-NG (`rquickjs`, no `parallel`/`bindgen`) workers with scoped relative-only ES module imports, 64 MiB memory cap, 2 MiB stack cap, and monotonic interrupt timeouts (`onRequest`/`onAccount`/`onProvider`/`load`: 15s, `onResponse`/`strategies`: 5s, `onEvent`/`onUsage`: 1s). Zero threads spawned when no plugins are enabled.
  - Hooks: `onRequest(body, ctx)` (supports `ctx.reject(status, message)`), `onAccount(account, ctx)` (deterministic HMAC-SHA256 `account.ref` keyed by `<config_dir>/account-ref.key`, `{skip: true}` skips candidate without cooldown), `onProvider(body, ctx)` (fresh per-try copy with `ctx.provider.origin`), `onEvent(ev, ctx)` (optional `events` allowlist, `null` drops, `: keepalive` & `[DONE]` pass through untouched), `onResponse(resp, ctx)` (non-streaming), `strategies[name](pool, seats, options)` (validated permutation, fail-open), and non-blocking `onUsage(row, options)` sharing the strategies worker's module state (1024-row bounded queue).
  - Unmodified JSON integers beyond ±`9007199254740991` are preserved across JS round-trips via fast-path path-hash restoration.
- **Agent wiring (`sparrow-wiring`)**:
  - Adapters for Claude Code (`settings.json`), Codex (`config.toml` via `toml_edit`), and OpenCode (`opencode.jsonc`/`opencode.json`/`config.json`).
  - Custom format-preserving JSONC editor handles `//` & `/* */` comments, trailing commas, UTF-8 BOM, CRLF/LF, and URLs containing `//`.
  - Atomic writes preserving existing Unix file modes; backup manifest at `~/.config/sparrow/wiring.json` stores original pre-first-connect values (with SHA-256 hashes for secrets) for drift detection and one-click `disconnect` restore.
  - **Magpie import**: `sparrow import magpie [--providers <file>] [--plugins <file>] [--dry-run] [--overwrite]` converts `providers.json` (normalizing Anthropic `/v1`, multi-key pools, routing strategies, groups) and local middleware/provider entries from `plugins.json`.

## 8. GPUI desktop app (M4)

`crates/gui` (`sparrow-gui`) is a pure thin client over `/api/v1/*` built with `gpui = "=0.3.0"`
and `gpui-component = "1.2.0"`, with feature parity with the embedded Web UI (Overview + live
SSE + Connectivity Tester, Providers & Accounts, Routing Groups + custom strategies + route
preview, Plugins & lazy Bun Sidecar, Agent Wiring).

- **Strict decoupling**: `gpui` / `gpui-component` live exclusively in `crates/gui/Cargo.toml`
  and `crates/gui` is omitted from `workspace.default-members`. Server checks, core tests, and
  container builds never download or compile GPUI.
- **Local daemon supervision**: on launch in Local mode, `LocalDaemonSupervisor` attaches to an
  existing daemon if `/healthz` responds, or spawns `sparrow serve` and cleanly terminates only
  GUI-started child processes on exit. Remote mode connects to any URL + Bearer token.
