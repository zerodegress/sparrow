# Sparrow — Design

A minimal Rust LLM gateway + agent model wiring tool, inspired by `yetone/magpie`.
The **daemon is the single source of truth**; CLI, Web UI and GPUI are thin clients of
one Management API.

## 1. Workspace

| crate | role | deps on GPUI |
|---|---|---|
| `sparrow-protocol` | Canonical IR + 4 protocol codecs (request/response/stream) | no |
| `sparrow-core` | config schema, account pool state machine, routing groups | no |
| `sparrow-server` | axum gateway endpoints + Management API (+ embedded Web UI, M3) | no |
| `sparrow-cli` | `sparrow` binary: `serve` + management client (+ wiring, M2) | no |
| `sparrow-wiring` (M2) | format-preserving agent config injection | no |
| `sparrow-plugin-runtime` (M2/M3) | rquickjs middleware pool + Bun sidecar | no |
| `sparrow-gui` (M4) | gpui desktop thin client | yes (excluded from server builds) |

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
| GET | `/api/v1/accounts` | runtime state (cooldown, failures, in-flight) |
| POST | `/api/v1/accounts/{provider}/{account}/reset` | clear cooldown |
| GET | `/api/v1/models` | resolvable model names |
| POST | `/api/v1/config/reload` | re-read config file |
| GET | `/api/v1/events` | SSE stream of request/account events |

Mutations are persisted atomically (tmp + rename). Secrets are masked in GET output.
Local UDS listener is planned for M3 alongside the Web UI.

Gateway endpoints: `POST /v1/chat/completions`, `POST /v1/responses`,
`POST /v1/messages`, `POST /v1beta/models/{model}:{generateContent|streamGenerateContent}`,
`GET /v1/models`. Client key via `Authorization: Bearer`, `x-api-key`,
`x-goog-api-key` or `?key=`.

## 6. Sidecar IPC (M3, sketch)

Bun host spawned lazily (`bun sidecar/bun-host/host.js`), newline-delimited JSON-RPC 2.0
over stdio: `init{plugins}`, `provider.list`, `auth.methods`, `auth.authorize`,
`auth.refresh`, `request.prepare{provider, request} → {url, headers, body}`.
Never started when no OpenCode plugin is enabled.

## 7. Plugins & wiring

Specified in M2 (rquickjs middleware: `onRequest/onEvent/onResponse`, gateway sort hook;
wiring via `toml_edit` / JSONC-preserving edits with backup manifests for `disconnect`).
