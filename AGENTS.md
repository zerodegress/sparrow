# AGENTS.md

This document defines the **mandatory constraints, architectural invariants, security rules, and verification workflow** for AI agents and contributors working in the `sparrow` repository. Read this file and [DESIGN.md](./DESIGN.md) before making changes.

## 1. Project Scope & Hard Boundaries

`sparrow` is a minimal, high-performance, low-memory Rust LLM gateway and multi-agent model manager inspired by `yetone/magpie`.

### In-Scope
1. **Unified LLM gateway & bidirectional protocol conversion**: OpenAI Chat Completions, OpenAI Responses, Anthropic Messages, and Gemini API (including SSE streaming, tool calls, reasoning/thinking blocks, and vendor extension field passthrough).
2. **Reverse proxy & multi-account pools**: Standard API keys, custom relay upstreams, and plugin-backed subscription account pools with cooldown and runtime state management.
3. **Routing groups & failover**: `group/<id>` aggregation with `order` / `rotate` / `weight` / `usage` / `<plugin>/<name>` strategies, with pre-TTFB failover only.
4. **Agent Wiring**: Five built-in agents (`claude`, `codex`, `opencode`, `dsh`, `ds-bot`) plus `*.agent.js` plugin-defined custom agents.
5. **Dual-runtime Magpie plugin compatibility**: `rquickjs` (QuickJS-NG) synchronous middleware, routing strategies, and custom agents + lazy Bun sidecar for OpenCode v1 npm provider/auth plugins.
6. **Three thin clients & container images**: CLI (`sparrow`), embedded Web UI (`web/` → `rust-embed`), standalone GPUI desktop app (`crates/gui`), and `docker/Dockerfile` `minimal` / `full` targets.

### Out-of-Scope (DO NOT Introduce)
You **MUST NOT** add any of the following Magpie subsystems or their dependencies:
- Library (MCP routing, Skills routing)
- Memory
- Artifacts
- Sessions aggregation
- TUI driver
- Local NER privacy masking
- Sync & Backup
- HTML Page plugins

If a request touches any of these areas, ask the user for explicit confirmation before implementing anything.

---

## 2. Hard Architectural Invariants

Do not violate any of these invariants when modifying the codebase:

### 2.1 Daemon as Single Source of Truth
- `sparrow-cli`, `web/`, and `sparrow-gui` MUST operate as thin clients communicating with the Daemon via the unified Management API (`/api/v1/*`, Bearer `admin_token`, optional UDS).
- Clients MUST NOT maintain independent business state or mutate core config directly (except offline/local CLI commands such as `serve`, `init`, `import`, and `wire`).
- All `POST` / `PUT` / `DELETE` config mutations MUST persist atomically (temporary file + `rename`).

### 2.2 Strict GPUI Decoupling
- `crates/gui` **MUST** remain outside `workspace.default-members` in the root [Cargo.toml](./Cargo.toml).
- Core and server crates (`protocol`, `core`, `wiring`, `plugin-runtime`, `server`, `cli`) **MUST NOT** depend directly or indirectly on `gpui`, `gpui-component`, or `gpui_platform`.
- In headless environments, `cargo check/test/clippy --workspace --exclude sparrow-gui` and `docker/Dockerfile` builds MUST always succeed without downloading or compiling GPUI.

### 2.3 Canonical IR Only
- `crates/protocol` may only implement `Inbound -> Canonical IR -> Outbound` (`decode_request` / `encode_request` / `decode_response` / `encode_response` plus stateful `StreamDecoder` / `StreamEncoder`).
- **DO NOT** write $N^2$ pairwise protocol-to-protocol translators.
- On the same-protocol fast path (inbound protocol == upstream protocol), pass through the raw request body unchanged except for rewriting the `model` field.
- Preserve and pass through vendor-critical extension fields: Anthropic `cache_control`, `thinking` signature, and `redacted_thinking`; OpenAI Responses `encrypted_content`; Gemini `thoughtSignature` (including on `functionCall`). Explicitly drop unverifiable cross-vendor thinking blocks during encoding.

### 2.4 Pre-TTFB Failover Only
- Failover to the next candidate in a routing group or account pool — and applying account cooldown (honoring `retry-after` on HTTP `429`) — is permitted **only before the first body byte** is received from upstream on connection failure, HTTP `408` / `429` / `5xx`, or quota errors.
- Once the first byte has started streaming downstream, **never silently switch candidates**; surface subsequent upstream errors in-stream using the protocol's native error event.
- Return non-`408`/`429` client `4xx` responses verbatim without triggering cooldown or retry.

### 2.5 Dual Plugin Runtime & Zero Idle Overhead
- **QuickJS-NG (`rquickjs`)**: Hosts `*.middleware.{js,mjs}`, `*.gateway.{js,mjs}`, and `*.agent.{js,mjs}` (plus `package.json` `magpie.middleware` / `magpie.gateway` / `sparrow.agent` / `magpie.agent`). Runs on a dedicated thread pool with memory, stack, and timeout limits; spawn **zero** worker threads when no JS plugins are enabled.
- **Bun Sidecar (`sidecar/bun-host/host.js`)**: Used strictly for OpenCode v1 (`@opencode-ai/plugin`) provider/auth npm plugins. **NEVER** spawn Bun:
  - when no provider plugin is enabled;
  - during `reload()`;
  - on `GET /api/v1/sidecar`.
  - Immediately terminate the Bun process when the last provider plugin is disabled or removed.
- **Custom Agent plugin security boundary**: `*.agent.{js,mjs}` `connect` / `disconnect` / `check` hooks MUST be **pure string transforms with zero filesystem access**. All atomic file I/O, permission preservation, drift detection, and rollback MUST live in Rust inside `crates/wiring`.

### 2.6 Surgical, Atomic, Reversible Agent Wiring
- Edit only the target fields while preserving comments, line endings, trailing commas, and unrelated entries:
  - JSON / JSONC: use the format-preserving editor in `crates/wiring/src/jsonc.rs`;
  - TOML: use `toml_edit`;
  - DSH / DS Bot `cordis.patch.yml`: split and edit top-level `- id:` YAML blocks verbatim, preserving comments and `!!js` tags.
- Write files using `sparrow_core::config::write_atomic_preserving_mode` (atomic replace preserving existing Unix file permissions).
- Store **only SHA-256 hashes** of secrets in `wiring.json`; never write plaintext keys to the manifest.
- Enforce Unix `0600` permissions on credential files (DSH/DS-Bot `.credentials.yaml` and sidecar `plugin-auth.json`).
- Every built-in or custom agent adapter MUST support **drift detection (`Drifted`)** and **`disconnect` restore** (including cleaning up newly created empty parent objects/tables).

---

## 3. Code Quality, Security & UI Parity Rules

- **No panics**: **NEVER** use `.unwrap()` or `.expect()` on request hot paths or in any non-test library code.
- **Error handling**: Use `thiserror` in library crates and `anyhow` in binaries (`sparrow-cli`, `sparrow-gui`).
- **Testing requirements**:
  - Protocol codec changes MUST add or update `insta` snapshot tests;
  - Agent wiring and agent plugin hook changes MUST cover connect → drift detection → disconnect round-trip tests;
  - Custom agent plugin tests MUST assert that the Bun sidecar was never spawned.
- **Secrets & logging**:
  - Management API `GET` responses MUST mask API keys and tokens;
  - Never write real secrets or `admin_token` from `~/.config/sparrow/config.toml` into logs, test output, docs, or commits.
- **Container size budget**: The `minimal` target in `docker/Dockerfile` MUST stay based on `distroless/static-debian12:nonroot` and remain `< 35 MB` (currently ~9 MB).
- **UI parity & embedded assets**:
  - Keep Web UI (`web/src/`) and GPUI desktop app (`crates/gui/src/`) aligned on features, information architecture (5-tab top bar: `Agent` / `Providers` / `Routing` / `Gateway` / `Plugins`), dark/light themes, and zh/en localization, reusing the same Management API.
  - Whenever `web/` changes, you **MUST** run `bun run --cwd web build` (or `mise run web-build`) before compiling `sparrow-server` or `sparrow-cli` so `rust-embed` bundles the latest `web/dist/`.
- **Cargo edition & deps**: The workspace uses Rust `edition = "2024"` and `resolver = "3"`. Manage shared dependency versions in the root `Cargo.toml` under `[workspace.dependencies]`.

---

## 4. Repository Layout

| Path | Responsibility |
|---|---|
| `crates/protocol/` | Canonical IR and bidirectional streaming codecs for 4 protocols (with `insta` snapshots) |
| `crates/core/` | Config schema, atomic writes, account pool & cooldown state machine, routing groups, Magpie import |
| `crates/wiring/` | 5 built-in agent format-preserving adapters, DSH/DS-Bot credential sync, custom agent declarative/hook engine |
| `crates/plugin-runtime/` | Pooled `rquickjs` engine (middleware/strategies/custom agents) + lazy Bun sidecar manager |
| `crates/server/` | `axum` gateway endpoints, Management API (TCP + UDS), `rust-embed` embedded Web UI |
| `crates/cli/` | Single-binary `sparrow` CLI (`serve`, management commands, `wire`, `plugin`, `import`) |
| `crates/gui/` | Standalone `sparrow-gui` desktop client (`gpui` + `gpui-component`) with local supervision & remote mode |
| `web/` | Lightweight Preact + Vite + TypeScript Web UI source (built into `web/dist/`) |
| `sidecar/bun-host/host.js` | Zero-dependency OpenCode v1 plugin Bun host (stdio / `--socket` UDS JSON-RPC 2.0) |
| `docker/Dockerfile` | Multi-stage builds for `minimal` (`< 35 MB`) and `full` (with `bun` and `bun-host`) |
| `DESIGN.md` | Architecture and interface specification (schema, IR, API, sidecar IPC) |

---

## 5. Toolchain, Version Control & Verification

### Toolchain & Tasks (`mise`)
Managed via [mise.toml](./mise.toml) (`rust 1.101`, `bun 1.5`, `node 22`, `pnpm`). Prefer `mise run <task>`:
- `mise run web-build` — Build Web UI assets to `web/dist/`
- `mise run check` — `cargo check --workspace --exclude sparrow-gui`
- `mise run test` — `cargo test --workspace --exclude sparrow-gui`
- `mise run lint` — `cargo clippy --workspace --exclude sparrow-gui --all-targets -- -D warnings`
- `mise run check-gui` — Check `sparrow-gui` compilation
- `mise run docker-minimal` / `mise run docker-full` — Build container images

### Version Control (`jj`)
This repository uses Jujutsu (`jj`).
- Always pass `--no-pager` for non-interactive commands (e.g., `jj --no-pager status`, `jj --no-pager diff`).
- Do NOT move bookmarks (e.g., `master`) or push unless explicitly requested by the user.
- Keep temporary artifacts, sensitive configs, `target/`, and other untracked outputs out of commits.

### Verification Checklist (by Scope)
1. Changes in `web/`: run `bun run --cwd web build`
2. Any Rust server/core change: run `mise run test` and `mise run lint` (zero failures, zero warnings)
3. Changes in `crates/gui/` or Management API contracts: run `cargo test -p sparrow-gui && cargo clippy -p sparrow-gui --all-targets -- -D warnings`
4. Changes in `docker/Dockerfile` or binary dependencies: run `mise run docker-minimal` and confirm image size `< 35 MB`
5. In your final response, report the exact commands executed, test outcomes, and anything left unverified (e.g., if a locally running daemon was not restarted).
