// Sparrow Bun Sidecar Host — compatible with Magpie / OpenCode v1 provider &
// auth plugins (@opencode-ai/plugin).
//
// Transport: newline-delimited JSON-RPC 2.0 over stdin/stdout (default) or a
// Unix Domain Socket when invoked with `--socket <path>`.
//
// Streaming fetch protocol:
//   1. { id, event: "head", status, headers }
//   2. { id, event: "chunk", data: "<base64>" }  (up to 64 KiB each)
//   3. { id, result: null }  (or { id, error: { message } })

import { AsyncLocalStorage } from "node:async_hooks";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import readline from "node:readline";
import { pathToFileURL } from "node:url";

const MAX_CHUNK_BYTES = 64 * 1024;
const INDEX_FILES = ["index.ts", "index.tsx", "index.js", "index.mjs", "index.cjs"];

// --- Transport --------------------------------------------------------------

const args = process.argv.slice(2);
const sockIdx = args.indexOf("--socket");
const socketPath = sockIdx >= 0 ? args[sockIdx + 1] : null;

let activeSend = (line) => {
  process.stdout.write(line);
};

function send(msg) {
  try {
    activeSend(JSON.stringify(msg) + "\n");
  } catch (err) {
    process.stderr.write(`sidecar send error: ${err?.message ?? err}\n`);
  }
}

// Redirect console output in stdio mode so plugins never corrupt JSON-RPC framing.
if (!socketPath) {
  for (const level of ["log", "info", "warn", "error", "debug"]) {
    console[level] = (...parts) => {
      const message = parts
        .map((p) => (typeof p === "string" ? p : safeStringify(p)))
        .join(" ")
        .slice(0, 2000);
      send({ event: "log", level: level === "log" ? "info" : level, message });
    };
  }
}

function safeStringify(v) {
  try {
    return JSON.stringify(v);
  } catch {
    return String(v);
  }
}

// --- State ------------------------------------------------------------------

const scope = new AsyncLocalStorage();
let dataDir = process.cwd();
let authFile = path.join(dataDir, "plugin-auth.json");
let sharedConfig = { provider: {} };
let loadedPlugins = []; // [{ id, path, hooks, options, error }]
let authHooks = new Map(); // providerId -> { spec, hooks, options }
let chatHeaderHooks = []; // [{ spec, fn }]
let providerConfigs = {}; // providerId -> config metadata
let sessions = new Map(); // sessionId -> { provider, key, authObj }
let inflightFetches = new Map(); // rpcId -> AbortController

// --- Auth Persistence (OpenCode auth.json shape, mode 0600) -----------------

function readAuthMap() {
  try {
    const raw = fs.readFileSync(authFile, "utf8");
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

function writeAuthMap(map) {
  const dir = path.dirname(authFile);
  fs.mkdirSync(dir, { recursive: true });
  const tmp = path.join(dir, `.${path.basename(authFile)}.tmp-${process.pid}-${Date.now()}`);
  fs.writeFileSync(tmp, JSON.stringify(map, null, 2) + "\n", { mode: 0o600 });
  try {
    fs.chmodSync(tmp, 0o600);
  } catch {}
  fs.renameSync(tmp, authFile);
}

function accountKey(provider, account) {
  if (!account || account === "default" || account === provider) return provider;
  return `${provider}#${account}`;
}

function accountSlotFromKey(provider, key) {
  if (key === provider) return "default";
  const prefix = `${provider}#`;
  return key.startsWith(prefix) ? key.slice(prefix.length) : key;
}

function scopedKey(provider) {
  const st = scope.getStore();
  if (st && st.provider === provider && st.key) return st.key;
  return provider;
}

function getAuthFor(provider) {
  const key = scopedKey(provider);
  const map = readAuthMap();
  const entry = map[key];
  return entry ? structuredClone(entry) : undefined;
}

function setAuthValue(provider, key, value) {
  const map = readAuthMap();
  map[key] = value;
  writeAuthMap(map);
  send({ event: "auth", provider, account: accountSlotFromKey(provider, key), key });
}

function removeAuthValue(provider, key) {
  const map = readAuthMap();
  if (key in map) {
    delete map[key];
    writeAuthMap(map);
  }
}

// --- OpenCode Plugin Loader -------------------------------------------------

function readJSON(file) {
  try {
    return JSON.parse(fs.readFileSync(file, "utf8"));
  } catch {
    return undefined;
  }
}

function resolveEntries(target) {
  const stat = fs.statSync(target, { throwIfNoEntry: false });
  if (!stat) throw new Error(`no such plugin: ${target}`);
  if (!stat.isDirectory()) return [path.resolve(target)];
  const out = [];
  const add = (v) => {
    if (typeof v === "string" && v.trim()) out.push(path.resolve(target, v.trim()));
  };
  const pick = (x) => (typeof x === "string" ? x : x?.import ?? x?.default);
  const pkg = readJSON(path.join(target, "package.json"));
  if (pkg) {
    const ex =
      pkg.exports && typeof pkg.exports === "object" && !Array.isArray(pkg.exports)
        ? pkg.exports
        : undefined;
    if (ex) add(pick(ex["./server"]));
    add(pkg.main);
    if (ex) add(pick(ex["."]));
    if (typeof pkg.exports === "string") add(pkg.exports);
  }
  for (const f of INDEX_FILES) {
    const p = path.join(target, f);
    if (fs.existsSync(p)) out.push(p);
  }
  if (out.length === 0) {
    throw new Error(`plugin at ${target} has no main/exports/index entry`);
  }
  return [...new Set(out)];
}

function extractPluginFns(mod) {
  const d = mod?.default;
  if (d && typeof d === "object" && ("server" in d || "id" in d || "tui" in d)) {
    return typeof d.server === "function" ? [d.server] : [];
  }
  const seen = new Set();
  const out = [];
  for (const v of Object.values(mod ?? {})) {
    if (seen.has(v)) continue;
    seen.add(v);
    if (typeof v === "function") out.push(v);
    else if (v && typeof v === "object" && typeof v.server === "function") out.push(v.server);
  }
  return out;
}

function makeStub(name) {
  return new Proxy(() => Promise.resolve({ data: undefined }), {
    get(_t, key) {
      if (key === "then") return undefined;
      return makeStub(`${name}.${String(key)}`);
    },
  });
}

function makeClient() {
  const known = {
    auth: {
      set: async (opts) => {
        const id = opts?.path?.id ?? opts?.id ?? opts?.providerID;
        const body = opts?.body ?? opts?.auth;
        if (typeof id === "string" && body && typeof body === "object") {
          setAuthValue(id, scopedKey(id), body);
        }
        return { data: true };
      },
      remove: async (opts) => {
        const id = opts?.path?.id ?? opts?.id ?? opts?.providerID;
        if (typeof id === "string") {
          removeAuthValue(id, scopedKey(id));
        }
        return { data: true };
      },
    },
    tui: {
      showToast: async (opts) => {
        const b = opts?.body ?? opts ?? {};
        send({
          event: "toast",
          title: b.title ?? "",
          message: String(b.message ?? ""),
          variant: b.variant ?? "info",
        });
        return { data: true };
      },
    },
    app: {
      log: async (opts) => {
        const b = opts?.body ?? opts ?? {};
        send({
          event: "log",
          level: b.level ?? "info",
          message: `[${b.service ?? "plugin"}] ${b.message ?? ""}`,
        });
        return { data: true };
      },
    },
    config: {
      get: async () => ({ data: sharedConfig }),
    },
  };

  const wrap = (obj, name) =>
    new Proxy(obj, {
      get(target, key) {
        if (key in target) {
          const v = target[key];
          return v && typeof v === "object" ? wrap(v, `${name}.${String(key)}`) : v;
        }
        if (key === "then") return undefined;
        return makeStub(`${name}.${String(key)}`);
      },
    });
  return wrap(known, "client");
}

function inferProtocol(pCfg) {
  const npm = String(pCfg?.npm ?? "").toLowerCase();
  if (npm.includes("anthropic")) return "anthropic";
  if (npm.includes("google") || npm.includes("gemini")) return "gemini";
  if (pCfg?.protocol) {
    const p = String(pCfg.protocol).toLowerCase();
    if (["openai_chat", "openai_responses", "anthropic", "gemini"].includes(p)) return p;
    if (p === "chat") return "openai_chat";
    if (p === "responses") return "openai_responses";
  }
  return "openai_chat";
}

function extractModels(pCfg) {
  const models = pCfg?.models;
  if (Array.isArray(models)) return models.map(String);
  if (models && typeof models === "object") return Object.keys(models);
  return [];
}

// --- RPC Handlers -----------------------------------------------------------

async function handleInit(params) {
  dataDir = params.dataDir || process.cwd();
  authFile = params.authFile || path.join(dataDir, "plugin-auth.json");
  sharedConfig = params.config && typeof params.config === "object" ? params.config : { provider: {} };
  if (!sharedConfig.provider || typeof sharedConfig.provider !== "object") {
    sharedConfig.provider = {};
  }

  loadedPlugins = [];
  authHooks = new Map();
  chatHeaderHooks = [];
  providerConfigs = structuredClone(sharedConfig.provider);
  sessions = new Map();

  const client = makeClient();
  const list = Array.isArray(params.plugins) ? params.plugins : [];
  const results = [];

  for (const p of list) {
    const options = p.options && typeof p.options === "object" ? p.options : {};
    const input = {
      client,
      project: { id: "sparrow", worktree: dataDir, time: { created: Date.now() } },
      directory: dataDir,
      worktree: dataDir,
      serverUrl: new URL("http://127.0.0.1:8787"),
      $: Bun.$,
      magpie: {
        option: (k) => options[k],
        options: () => structuredClone(options),
        account: (id) => scopedKey(id),
      },
    };

    try {
      const candidates = resolveEntries(p.path);
      let fns = [];
      let lastErr = null;
      for (const file of candidates) {
        try {
          const mod = await import(pathToFileURL(file).href);
          fns = extractPluginFns(mod);
          if (fns.length > 0) break;
        } catch (err) {
          lastErr = err;
        }
      }
      if (fns.length === 0) {
        throw lastErr ?? new Error("exports no OpenCode plugin function");
      }
      const provIds = [];
      for (const fn of fns) {
        const res = await fn(input, options);
        const hooks = res && typeof res === "object" ? res : {};
        if (typeof hooks.config === "function") {
          await hooks.config(sharedConfig);
          if (sharedConfig.provider && typeof sharedConfig.provider === "object") {
            providerConfigs = { ...providerConfigs, ...sharedConfig.provider };
          }
        }
        if (hooks.auth && typeof hooks.auth === "object" && typeof hooks.auth.provider === "string") {
          const pid = hooks.auth.provider;
          authHooks.set(pid, { id: p.id, spec: p.path, auth: hooks.auth, options });
          provIds.push(pid);
        }
        if (typeof hooks["chat.headers"] === "function") {
          chatHeaderHooks.push({ spec: p.path, fn: hooks["chat.headers"] });
        }
        loadedPlugins.push({ id: p.id, path: p.path, hooks, options });
      }
      results.push({ id: p.id, path: p.path, providers: provIds });
    } catch (err) {
      const message = String(err?.message ?? err);
      loadedPlugins.push({ id: p.id, path: p.path, error: message });
      results.push({ id: p.id, path: p.path, providers: [], error: message });
    }
  }

  return { loaded: results };
}

function listAccountsFor(provider, authMap) {
  const out = [];
  const prefix = `${provider}#`;
  for (const [k, v] of Object.entries(authMap)) {
    if (k === provider || k.startsWith(prefix)) {
      const slot = accountSlotFromKey(provider, k);
      const expired =
        v && typeof v.expires === "number" && v.expires > 0 ? v.expires < Date.now() : false;
      out.push({ id: slot, key: k, type: v?.type ?? "api", expired });
    }
  }
  return out;
}

async function handleProviderList() {
  const authMap = readAuthMap();
  const ids = new Set([...authHooks.keys(), ...Object.keys(providerConfigs)]);
  const providers = [];
  for (const pid of ids) {
    const entry = authHooks.get(pid);
    const pCfg = providerConfigs[pid] ?? {};
    const authMethods = (entry?.auth?.methods ?? []).map((m, index) => ({
      index,
      type: m?.type ?? "api",
      label: m?.label ?? m?.type ?? "Sign in",
      prompts: Array.isArray(m?.prompts) ? m.prompts : [],
    }));
    const baseUrl =
      pCfg?.options?.baseURL ?? pCfg?.options?.baseUrl ?? pCfg?.baseURL ?? pCfg?.baseUrl ?? "";
    providers.push({
      id: pid,
      plugin_id: entry?.id ?? "",
      name: pCfg?.name ?? pid,
      protocol: inferProtocol(pCfg),
      base_url: String(baseUrl || ""),
      models: extractModels(pCfg),
      auth_methods: authMethods,
      accounts: listAccountsFor(pid, authMap),
    });
  }
  return { providers };
}

async function handleSetApiKey(params) {
  const { provider, account, key } = params;
  if (!provider || typeof key !== "string" || !key.trim()) {
    throw new Error("provider and non-empty key are required");
  }
  const k = accountKey(provider, account);
  setAuthValue(provider, k, { type: "api", key: key.trim() });
  return { ok: true, account: accountSlotFromKey(provider, k), key: k };
}

async function handleAuthorize(params) {
  const { provider, method = 0, inputs, account } = params;
  const entry = authHooks.get(provider);
  if (!entry) throw new Error(`no auth hook registered for provider ${provider}`);
  const m = entry.auth.methods?.[method];
  if (!m) throw new Error(`no auth method ${method} for provider ${provider}`);
  const key = accountKey(provider, account);
  if (m.type === "oauth") {
    const authObj = await scope.run({ provider, key }, () =>
      m.authorize(m.prompts?.length ? inputs ?? {} : undefined),
    );
    if (authObj?.type === "failed") {
      return { ok: false, error: authObj.error ?? "authorization failed" };
    }
    if (typeof authObj?.callback !== "function") {
      return { ok: false, error: "plugin oauth method returned no callback" };
    }
    const session = randomUUID();
    sessions.set(session, { provider, key, authObj });
    return {
      ok: true,
      session,
      url: authObj.url ?? "",
      instructions: authObj.instructions ?? "",
      method: authObj.method ?? "code",
    };
  }
  if (typeof m.authorize === "function") {
    const res = await scope.run({ provider, key }, () => m.authorize(inputs ?? {}));
    if (res?.type === "success") {
      const saved = "key" in res ? { type: "api", key: res.key } : res;
      setAuthValue(provider, key, saved);
      return { ok: true, account: accountSlotFromKey(provider, key) };
    }
    return { ok: false, error: res?.error ?? "authorization failed" };
  }
  throw new Error(`auth method ${method} has no authorize function`);
}

async function handleCallback(params) {
  const { session, code } = params;
  const s = sessions.get(session);
  if (!s) throw new Error("unknown or expired oauth session");
  sessions.delete(session);
  const res = await scope.run({ provider: s.provider, key: s.key }, () =>
    s.authObj.method === "code" ? s.authObj.callback(code ?? "") : s.authObj.callback(),
  );
  if (!res || res.type !== "success") {
    return { ok: false, error: res?.error ?? "oauth callback failed" };
  }
  const saved =
    "refresh" in res || "key" in res
      ? res
      : typeof res.access === "string"
        ? { ...res, refresh: "" }
        : null;
  if (!saved) return { ok: false, error: "oauth callback returned no credential" };
  setAuthValue(s.provider, s.key, saved);
  return { ok: true, account: accountSlotFromKey(s.provider, s.key) };
}

async function handleRemoveAuth(params) {
  const { provider, account } = params;
  if (!provider) throw new Error("provider is required");
  removeAuthValue(provider, accountKey(provider, account));
  return { ok: true };
}

async function handleFetch(id, params) {
  const { provider, account, model, url, method = "POST", headers = {}, body } = params;
  const ctl = new AbortController();
  inflightFetches.set(id, ctl);
  try {
    const key = accountKey(provider, account);
    const entry = authHooks.get(provider);
    const pCfg = providerConfigs[provider] ?? {};
    const out = await scope.run({ provider, key }, async () => {
      let loaderOpts = {};
      if (entry && typeof entry.auth.loader === "function") {
        const res = await entry.auth.loader(() => getAuthFor(provider), pCfg);
        if (res && typeof res === "object") loaderOpts = res;
      }
      const h = new Headers();
      if (loaderOpts.apiKey && !headers.authorization && !headers.Authorization) {
        h.set("authorization", `Bearer ${loaderOpts.apiKey}`);
      }
      for (const [k, v] of Object.entries(loaderOpts.headers ?? {})) {
        h.set(k, String(v));
      }
      for (const [k, v] of Object.entries(headers)) {
        h.set(k, String(v));
      }
      for (const ch of chatHeaderHooks) {
        const draft = { headers: {} };
        try {
          await ch.fn({ agent: "build", model: { id: model, providerID: provider } }, draft);
          for (const [k, v] of Object.entries(draft.headers)) h.set(k, String(v));
        } catch (err) {
          send({ event: "log", level: "warn", message: `${ch.spec}: chat.headers: ${err?.message ?? err}` });
        }
      }
      const targetUrl =
        typeof url === "string" && url
          ? url
          : `${String(loaderOpts.baseURL ?? pCfg?.options?.baseURL ?? "").replace(/\/+$/, "")}/chat/completions`;
      const f = typeof loaderOpts.fetch === "function" ? loaderOpts.fetch : fetch;
      const reqBody =
        body == null ? undefined : typeof body === "string" ? body : JSON.stringify(body);
      const res = await f(targetUrl, {
        method,
        headers: h,
        body: reqBody,
        signal: ctl.signal,
      });
      const rh = {};
      res.headers.forEach((v, k) => {
        rh[k] = v;
      });
      send({ id, event: "head", status: res.status, headers: rh });
      if (res.body) {
        for await (const chunk of res.body) {
          if (ctl.signal.aborted) break;
          const buf = Buffer.isBuffer(chunk)
            ? chunk
            : ArrayBuffer.isView(chunk)
              ? Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength)
              : Buffer.from(chunk);
          for (let off = 0; off < buf.length; off += MAX_CHUNK_BYTES) {
            const slice = buf.subarray(off, Math.min(off + MAX_CHUNK_BYTES, buf.length));
            send({ id, event: "chunk", data: slice.toString("base64") });
          }
        }
      }
      return null;
    });
    send({ id, result: out });
  } catch (err) {
    send({ id, error: { message: String(err?.message ?? err) } });
  } finally {
    inflightFetches.delete(id);
  }
}

async function dispatch(raw) {
  let msg;
  try {
    msg = JSON.parse(raw);
  } catch {
    return;
  }
  const { id, method, params = {} } = msg;
  if (method === "abort") {
    const ctl = inflightFetches.get(params.id);
    if (ctl) ctl.abort();
    if (id != null) send({ id, result: { ok: true } });
    return;
  }
  if (method === "fetch") {
    void handleFetch(id, params);
    return;
  }
  try {
    let result;
    switch (method) {
      case "ping":
        result = { ok: true, pid: process.pid };
        break;
      case "init":
        result = await handleInit(params);
        break;
      case "provider.list":
        result = await handleProviderList();
        break;
      case "auth.setApiKey":
        result = await handleSetApiKey(params);
        break;
      case "auth.authorize":
        result = await handleAuthorize(params);
        break;
      case "auth.callback":
        result = await handleCallback(params);
        break;
      case "auth.remove":
        result = await handleRemoveAuth(params);
        break;
      default:
        throw new Error(`unknown method: ${method}`);
    }
    if (id != null) send({ id, result });
  } catch (err) {
    if (id != null) send({ id, error: { message: String(err?.message ?? err) } });
  }
}

function attachStream(input, writeFn, onClose) {
  activeSend = writeFn;
  const rl = readline.createInterface({ input, crlfDelay: Infinity });
  rl.on("line", (line) => {
    const trimmed = line.trim();
    if (trimmed) void dispatch(trimmed);
  });
  rl.on("close", onClose);
}

if (socketPath) {
  try {
    fs.unlinkSync(socketPath);
  } catch {}
  const server = net.createServer((sock) => {
    attachStream(sock, (line) => sock.write(line), () => {});
  });
  server.listen(socketPath, () => {
    try {
      fs.chmodSync(socketPath, 0o600);
    } catch {}
    process.stderr.write(`sparrow bun-host listening on ${socketPath}\n`);
  });
  const cleanup = () => {
    try {
      fs.unlinkSync(socketPath);
    } catch {}
    process.exit(0);
  };
  process.on("SIGTERM", cleanup);
  process.on("SIGINT", cleanup);
} else {
  attachStream(process.stdin, (line) => process.stdout.write(line), () => process.exit(0));
}
