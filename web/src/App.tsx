import { useEffect, useState } from "preact/hooks";
import { api, getToken, setToken, subscribeEvents } from "./api";

type Tab = "overview" | "providers" | "groups" | "plugins" | "wiring";

function StatusPill({ value }: { value: string }) {
  const cls =
    value === "ready" || value === "connected" || value === "running" || value === "yes"
      ? "ok"
      : value === "cooldown" || value === "drifted"
        ? "warn"
        : value === "disabled" || value === "error"
          ? "err"
          : "";
  return <span class={`pill ${cls}`}>{value}</span>;
}

export function App() {
  const [authed, setAuthed] = useState(Boolean(getToken()));
  const [tokenInput, setTokenInput] = useState("");
  const [loginErr, setLoginErr] = useState("");
  const [tab, setTab] = useState<Tab>("overview");
  const [toast, setToast] = useState<{ msg: string; err?: boolean } | null>(null);

  const [status, setStatus] = useState<any>(null);
  const [providers, setProviders] = useState<any[]>([]);
  const [accounts, setAccounts] = useState<any[]>([]);
  const [groups, setGroups] = useState<any[]>([]);
  const [plugins, setPlugins] = useState<any[]>([]);
  const [strategies, setStrategies] = useState<any[]>([]);
  const [sidecar, setSidecar] = useState<any>(null);
  const [wiring, setWiring] = useState<any[]>([]);
  const [models, setModels] = useState<string[]>([]);
  const [events, setEvents] = useState<any[]>([]);

  const notify = (msg: string, err = false) => {
    setToast({ msg, err });
    setTimeout(() => setToast(null), 3200);
  };

  const refresh = async () => {
    try {
      const [st, pv, ac, gr, pl, sr, sc, wi, md] = await Promise.all([
        api("/status"),
        api("/providers"),
        api("/accounts"),
        api("/groups"),
        api("/plugins"),
        api("/strategies"),
        api("/sidecar"),
        api("/wiring"),
        api("/models"),
      ]);
      setStatus(st);
      setProviders(pv);
      setAccounts(ac);
      setGroups(gr);
      setPlugins(pl);
      setStrategies(sr);
      setSidecar(sc);
      setWiring(wi);
      setModels(md);
      setAuthed(true);
    } catch (e: any) {
      if (e?.message === "UNAUTHORIZED") {
        setAuthed(false);
      } else {
        notify(String(e?.message ?? e), true);
      }
    }
  };

  useEffect(() => {
    refresh();
  }, []);

  useEffect(() => {
    if (!authed) return;
    return subscribeEvents((ev) => {
      setEvents((prev) => [ev, ...prev].slice(0, 60));
    });
  }, [authed]);

  const submitLogin = async (e: Event) => {
    e.preventDefault();
    setLoginErr("");
    setToken(tokenInput);
    try {
      await api("/status");
      await refresh();
    } catch {
      setToken("");
      setLoginErr("Invalid admin token.");
    }
  };

  if (!authed) {
    return (
      <div class="login-wrap">
        <form class="login-card" onSubmit={submitLogin}>
          <div class="brand" style="padding:0 0 12px">
            <span class="brand-dot" />
            Sparrow
          </div>
          <p class="muted" style="margin:0 0 16px">
            Enter your <span class="mono">admin_token</span> from <span class="mono">config.toml</span>.
          </p>
          <div class="field" style="margin-bottom:14px">
            <input
              type="password"
              placeholder="sp-admin-..."
              value={tokenInput}
              onInput={(e) => setTokenInput((e.target as HTMLInputElement).value)}
              autofocus
            />
          </div>
          {loginErr && (
            <div class="pill err" style="margin-bottom:12px">
              {loginErr}
            </div>
          )}
          <button class="btn primary" style="width:100%" type="submit">
            Sign in
          </button>
        </form>
      </div>
    );
  }

  return (
    <div class="layout">
      <aside class="sidebar">
        <div class="brand">
          <span class="brand-dot" />
          Sparrow
        </div>
        {(
          [
            ["overview", "Overview"],
            ["providers", "Providers"],
            ["groups", "Routing Groups"],
            ["plugins", "Plugins & Sidecar"],
            ["wiring", "Agent Wiring"],
          ] as [Tab, string][]
        ).map(([id, label]) => (
          <button class={`nav-btn ${tab === id ? "active" : ""}`} onClick={() => setTab(id)}>
            {label}
          </button>
        ))}
        <div class="sidebar-foot">
          <button class="btn sm" onClick={() => refresh()}>
            Refresh
          </button>
          <button
            class="btn sm"
            onClick={async () => {
              await api("/config/reload", { method: "POST" });
              notify("Config reloaded");
              refresh();
            }}
          >
            Reload config
          </button>
          <button
            class="btn sm danger"
            onClick={() => {
              setToken("");
              setAuthed(false);
            }}
          >
            Sign out
          </button>
        </div>
      </aside>
      <main>
        {tab === "overview" && <OverviewTab status={status} models={models} events={events} notify={notify} />}
        {tab === "providers" && (
          <ProvidersTab providers={providers} accounts={accounts} refresh={refresh} notify={notify} />
        )}
        {tab === "groups" && (
          <GroupsTab groups={groups} providers={providers} strategies={strategies} refresh={refresh} notify={notify} />
        )}
        {tab === "plugins" && (
          <PluginsTab plugins={plugins} strategies={strategies} sidecar={sidecar} refresh={refresh} notify={notify} />
        )}
        {tab === "wiring" && <WiringTab wiring={wiring} models={models} refresh={refresh} notify={notify} />}
      </main>
      {toast && <div class={`toast ${toast.err ? "err" : ""}`}>{toast.msg}</div>}
    </div>
  );
}

function OverviewTab({ status, models, events, notify }: any) {
  const [model, setModel] = useState(models[0] ?? "");
  const [prompt, setPrompt] = useState("Reply with ok.");
  const [testing, setTesting] = useState(false);
  const [result, setResult] = useState<any>(null);

  useEffect(() => {
    if (!model && models.length) setModel(models[0]);
  }, [models]);

  const runTest = async (e: Event) => {
    e.preventDefault();
    if (!model) return;
    setTesting(true);
    setResult(null);
    try {
      const res = await api("/test", {
        method: "POST",
        body: JSON.stringify({ model, prompt }),
      });
      setResult(res);
    } catch (err: any) {
      notify(String(err?.message ?? err), true);
    } finally {
      setTesting(false);
    }
  };

  return (
    <>
      <h1>Overview</h1>
      <div class="grid grid-4" style="margin-bottom:16px">
        <div class="card">
          <div class="kpi-label">Providers</div>
          <div class="kpi-value">{status?.providers ?? 0}</div>
        </div>
        <div class="card">
          <div class="kpi-label">Groups</div>
          <div class="kpi-value">{status?.groups ?? 0}</div>
        </div>
        <div class="card">
          <div class="kpi-label">Requests</div>
          <div class="kpi-value">{status?.requests_total ?? 0}</div>
        </div>
        <div class="card">
          <div class="kpi-label">Bun Sidecar</div>
          <div class="kpi-value" style="font-size:18px;margin-top:9px">
            <StatusPill value={status?.sidecar_running ? "running" : "idle (0 MB)"} />
          </div>
        </div>
      </div>

      <div class="card">
        <h2>Connectivity Tester</h2>
        <form class="row" onSubmit={runTest}>
          <select value={model} onChange={(e) => setModel((e.target as HTMLSelectElement).value)}>
            {models.length === 0 && <option value="">No models configured</option>}
            {models.map((m: string) => (
              <option value={m}>{m}</option>
            ))}
          </select>
          <input
            style="flex:1;min-width:180px"
            value={prompt}
            onInput={(e) => setPrompt((e.target as HTMLInputElement).value)}
            placeholder="Probe prompt"
          />
          <button class="btn primary" type="submit" disabled={testing || !model}>
            {testing ? "Testing..." : "Test"}
          </button>
        </form>
        {result && (
          <div style="margin-top:12px" class="mono">
            <StatusPill value={result.ok ? "ok" : "error"} /> {result.status} · {result.latency_ms}ms ·{" "}
            {result.provider}/{result.upstream_model}@{result.account}
            <div class="muted" style="margin-top:6px">
              {result.preview ?? result.error}
            </div>
          </div>
        )}
      </div>

      <div class="card">
        <h2>Live Request Log</h2>
        <table>
          <thead>
            <tr>
              <th>Model</th>
              <th>Provider / Account</th>
              <th>Upstream Model</th>
              <th>Status</th>
              <th>Latency</th>
              <th>Failover</th>
            </tr>
          </thead>
          <tbody>
            {events.length === 0 && (
              <tr>
                <td colSpan={6} class="muted">
                  Waiting for requests on <span class="mono">/api/v1/events</span>...
                </td>
              </tr>
            )}
            {events.map((ev: any) => (
              <tr>
                <td class="mono">{ev.model}</td>
                <td class="mono">
                  {ev.provider}@{ev.account}
                </td>
                <td class="mono">{ev.upstream_model}</td>
                <td>
                  <span class={`pill ${ev.status < 400 ? "ok" : "err"}`}>{ev.status}</span>
                </td>
                <td class="mono">{ev.ms}ms</td>
                <td class="muted mono">{ev.failed_before?.length ? ev.failed_before.join(", ") : "-"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}

function ProvidersTab({ providers, accounts, refresh, notify }: any) {
  const [id, setId] = useState("");
  const [protocol, setProtocol] = useState("openai_chat");
  const [baseUrl, setBaseUrl] = useState("https://api.openai.com/v1");
  const [models, setModels] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [strategy, setStrategy] = useState("order");

  const add = async (e: Event) => {
    e.preventDefault();
    try {
      await api("/providers", {
        method: "POST",
        body: JSON.stringify({
          id: id.trim(),
          protocol,
          base_url: baseUrl.trim(),
          models: models
            .split(",")
            .map((s) => s.trim())
            .filter(Boolean),
          account_strategy: strategy,
          cooldown_secs: 60,
          enabled: true,
          accounts: [{ id: "main", api_key: apiKey.trim(), weight: 1, enabled: true }],
        }),
      });
      setId("");
      setModels("");
      setApiKey("");
      notify("Provider added");
      refresh();
    } catch (err: any) {
      notify(String(err?.message ?? err), true);
    }
  };

  return (
    <>
      <h1>Providers & Accounts</h1>
      <div class="card">
        <h2>Add Provider</h2>
        <form onSubmit={add}>
          <div class="form-grid">
            <div class="field">
              <label>ID</label>
              <input required value={id} onInput={(e) => setId((e.target as HTMLInputElement).value)} placeholder="openai" />
            </div>
            <div class="field">
              <label>Protocol</label>
              <select value={protocol} onChange={(e) => setProtocol((e.target as HTMLSelectElement).value)}>
                <option value="openai_chat">openai_chat</option>
                <option value="openai_responses">openai_responses</option>
                <option value="anthropic">anthropic</option>
                <option value="gemini">gemini</option>
              </select>
            </div>
            <div class="field">
              <label>Base URL</label>
              <input required value={baseUrl} onInput={(e) => setBaseUrl((e.target as HTMLInputElement).value)} />
            </div>
            <div class="field">
              <label>Models (comma separated)</label>
              <input
                value={models}
                onInput={(e) => setModels((e.target as HTMLInputElement).value)}
                placeholder="gpt-4.1, gpt-4.1-mini"
              />
            </div>
            <div class="field">
              <label>API Key</label>
              <input type="password" value={apiKey} onInput={(e) => setApiKey((e.target as HTMLInputElement).value)} />
            </div>
            <div class="field">
              <label>Account Strategy</label>
              <select value={strategy} onChange={(e) => setStrategy((e.target as HTMLSelectElement).value)}>
                <option value="order">order</option>
                <option value="rotate">rotate</option>
                <option value="weight">weight</option>
                <option value="usage">usage</option>
              </select>
            </div>
          </div>
          <button class="btn primary" type="submit">
            Add Provider
          </button>
        </form>
      </div>

      <div class="card">
        <h2>Configured Providers</h2>
        <table>
          <thead>
            <tr>
              <th>ID</th>
              <th>Protocol</th>
              <th>Base URL</th>
              <th>Models</th>
              <th>Accounts</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {providers.map((p: any) => (
              <tr>
                <td class="mono">
                  {p.id} {p.plugin && <span class="pill accent">plugin</span>}
                </td>
                <td class="mono">{p.protocol}</td>
                <td class="mono muted">{p.base_url}</td>
                <td class="mono">{(p.models ?? []).join(", ") || "-"}</td>
                <td>{p.accounts?.length ?? 0}</td>
                <td>
                  <button
                    class="btn sm danger"
                    onClick={async () => {
                      try {
                        await api(`/providers/${p.id}`, { method: "DELETE" });
                        notify(`Deleted ${p.id}`);
                        refresh();
                      } catch (err: any) {
                        notify(String(err?.message ?? err), true);
                      }
                    }}
                  >
                    Delete
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      <div class="card">
        <h2>Account Pool Runtime</h2>
        <table>
          <thead>
            <tr>
              <th>Provider</th>
              <th>Account</th>
              <th>Status</th>
              <th>Cooldown</th>
              <th>Req / Fail</th>
              <th>Last Error</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {accounts.map((a: any) => (
              <tr>
                <td class="mono">{a.provider}</td>
                <td class="mono">{a.account}</td>
                <td>
                  <StatusPill value={a.status} />
                </td>
                <td class="mono">{a.cooldown_remaining_secs}s</td>
                <td class="mono">
                  {a.requests} / {a.failures}
                </td>
                <td class="muted mono">{a.last_error ?? "-"}</td>
                <td>
                  {a.status === "cooldown" && (
                    <button
                      class="btn sm"
                      onClick={async () => {
                        await api(`/accounts/${a.provider}/${a.account}/reset`, { method: "POST" });
                        notify("Cooldown reset");
                        refresh();
                      }}
                    >
                      Reset
                    </button>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}

function GroupsTab({ groups, strategies, refresh, notify }: any) {
  const [id, setId] = useState("");
  const [strategy, setStrategy] = useState("order");
  const [membersText, setMembersText] = useState("");
  const [previewModel, setPreviewModel] = useState("");
  const [preview, setPreview] = useState<any[] | null>(null);

  const stratOptions = ["order", "rotate", "weight", "usage", ...strategies.map((s: any) => s.id)];

  const addGroup = async (e: Event) => {
    e.preventDefault();
    const members = membersText
      .split("\n")
      .map((l) => l.trim())
      .filter(Boolean)
      .map((line) => {
        const [pm, w] = line.split("*");
        const [provider, model] = pm.split("/");
        return { provider, model, weight: Number(w) || 1 };
      });
    try {
      await api("/groups", {
        method: "POST",
        body: JSON.stringify({ id: id.trim(), strategy, enabled: true, members }),
      });
      setId("");
      setMembersText("");
      notify("Group created");
      refresh();
    } catch (err: any) {
      notify(String(err?.message ?? err), true);
    }
  };

  return (
    <>
      <h1>Routing Groups</h1>
      <div class="card">
        <h2>Create Group</h2>
        <form onSubmit={addGroup}>
          <div class="form-grid">
            <div class="field">
              <label>ID (exposed as group/&lt;id&gt;)</label>
              <input required value={id} onInput={(e) => setId((e.target as HTMLInputElement).value)} placeholder="smart" />
            </div>
            <div class="field">
              <label>Strategy</label>
              <select value={strategy} onChange={(e) => setStrategy((e.target as HTMLSelectElement).value)}>
                {stratOptions.map((s) => (
                  <option value={s}>{s}</option>
                ))}
              </select>
            </div>
          </div>
          <div class="field" style="margin-bottom:12px">
            <label>Members (one per line: provider/model[*weight])</label>
            <textarea
              rows={3}
              value={membersText}
              onInput={(e) => setMembersText((e.target as HTMLTextAreaElement).value)}
              placeholder={"anthropic/claude-sonnet-4-5\nopenai/gpt-4.1*2"}
            />
          </div>
          <button class="btn primary" type="submit">
            Create Group
          </button>
        </form>
      </div>

      <div class="card">
        <h2>Groups</h2>
        <table>
          <thead>
            <tr>
              <th>Model</th>
              <th>Strategy</th>
              <th>Members</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {groups.map((g: any) => (
              <tr>
                <td class="mono">group/{g.id}</td>
                <td>
                  <span class="pill accent">{g.strategy}</span>
                </td>
                <td class="mono">
                  {(g.members ?? [])
                    .map((m: any) => `${m.provider}/${m.model}${m.weight > 1 ? `*${m.weight}` : ""}`)
                    .join(" → ")}
                </td>
                <td class="row">
                  <button
                    class="btn sm"
                    onClick={async () => {
                      const plan = await api(`/route/group/${g.id}`);
                      setPreviewModel(`group/${g.id}`);
                      setPreview(plan);
                    }}
                  >
                    Preview
                  </button>
                  <button
                    class="btn sm danger"
                    onClick={async () => {
                      await api(`/groups/${g.id}`, { method: "DELETE" });
                      notify(`Deleted group/${g.id}`);
                      refresh();
                    }}
                  >
                    Delete
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        {preview && (
          <div style="margin-top:14px">
            <div class="muted" style="margin-bottom:6px">
              Candidate plan for <span class="mono">{previewModel}</span>:
            </div>
            <div class="mono">
              {preview.map((c, i) => (
                <div>
                  {i + 1}. {c.provider}/{c.model}@{c.account} ({c.protocol})
                </div>
              ))}
            </div>
          </div>
        )}
      </div>
    </>
  );
}

function PluginsTab({ plugins, strategies, sidecar, refresh, notify }: any) {
  const [id, setId] = useState("");
  const [path, setPath] = useState("");
  const [kind, setKind] = useState("auto");
  const [discovered, setDiscovered] = useState<any[]>(sidecar?.cached_providers ?? []);
  const [authKey, setAuthKey] = useState("");

  const addPlugin = async (e: Event) => {
    e.preventDefault();
    try {
      await api("/plugins", {
        method: "POST",
        body: JSON.stringify({ id: id.trim(), path: path.trim(), kind, enabled: true }),
      });
      setId("");
      setPath("");
      notify("Plugin added");
      refresh();
    } catch (err: any) {
      notify(String(err?.message ?? err), true);
    }
  };

  const discover = async (sync = false) => {
    try {
      const res = await api("/sidecar/providers", {
        method: "POST",
        body: JSON.stringify({ sync }),
      });
      setDiscovered(res.providers ?? []);
      notify(sync ? "Synced plugin providers into config" : "Discovered plugin providers");
      refresh();
    } catch (err: any) {
      notify(String(err?.message ?? err), true);
    }
  };

  return (
    <>
      <h1>Plugins & Bun Sidecar</h1>
      <div class="card">
        <h2>Add Plugin</h2>
        <form onSubmit={addPlugin}>
          <div class="form-grid">
            <div class="field">
              <label>ID</label>
              <input required value={id} onInput={(e) => setId((e.target as HTMLInputElement).value)} placeholder="my-plugin" />
            </div>
            <div class="field">
              <label>Path (file or directory)</label>
              <input
                required
                value={path}
                onInput={(e) => setPath((e.target as HTMLInputElement).value)}
                placeholder="/path/to/plugin.middleware.js"
              />
            </div>
            <div class="field">
              <label>Kind</label>
              <select value={kind} onChange={(e) => setKind((e.target as HTMLSelectElement).value)}>
                <option value="auto">auto</option>
                <option value="middleware">middleware (rquickjs)</option>
                <option value="provider">provider (Bun sidecar)</option>
              </select>
            </div>
          </div>
          <button class="btn primary" type="submit">
            Add Plugin
          </button>
        </form>
      </div>

      <div class="card">
        <h2>Installed Plugins</h2>
        <table>
          <thead>
            <tr>
              <th>ID</th>
              <th>Kind</th>
              <th>State</th>
              <th>Hooks / Strategies</th>
              <th>Calls / Avg</th>
              <th>Failures</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {plugins.map((p: any) => (
              <tr>
                <td class="mono">{p.id}</td>
                <td>
                  <span class="pill">{p.kind}</span>
                </td>
                <td>
                  <StatusPill value={p.error ? "error" : p.enabled ? "yes" : "disabled"} />
                </td>
                <td class="mono muted">
                  {[...(p.hooks ?? []), ...(p.strategies ?? [])].join(", ") || p.error || "-"}
                </td>
                <td class="mono">
                  {p.calls} / {Number(p.avg_micros ?? 0).toFixed(1)}µs
                </td>
                <td class="mono">{p.failures}</td>
                <td>
                  <button
                    class="btn sm danger"
                    onClick={async () => {
                      await api(`/plugins/${p.id}`, { method: "DELETE" });
                      notify(`Removed ${p.id}`);
                      refresh();
                    }}
                  >
                    Remove
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      <div class="card">
        <div class="row-between" style="margin-bottom:10px">
          <h2 style="margin:0">
            Bun Sidecar <StatusPill value={sidecar?.running ? "running" : "idle (0 MB)"} />
          </h2>
          <div class="row">
            <button class="btn sm" onClick={() => discover(false)}>
              Discover Providers
            </button>
            <button class="btn sm primary" onClick={() => discover(true)}>
              Sync to Config
            </button>
          </div>
        </div>
        <div class="muted" style="margin-bottom:10px">
          Transport: <span class="mono">{sidecar?.transport ?? "stdio"}</span> · Active provider plugins:{" "}
          <span class="mono">{(sidecar?.configured_plugins ?? []).join(", ") || "none"}</span>
        </div>
        {discovered.length > 0 && (
          <table>
            <thead>
              <tr>
                <th>Provider</th>
                <th>Protocol</th>
                <th>Models</th>
                <th>Accounts</th>
                <th>API Key Auth</th>
              </tr>
            </thead>
            <tbody>
              {discovered.map((dp: any) => (
                <tr>
                  <td class="mono">{dp.id}</td>
                  <td class="mono">{dp.protocol}</td>
                  <td class="mono">{(dp.models ?? []).join(", ") || "-"}</td>
                  <td class="mono">{(dp.accounts ?? []).map((a: any) => a.id).join(", ") || "-"}</td>
                  <td class="row">
                    <input
                      type="password"
                      placeholder="API key"
                      style="width:130px;padding:4px 8px"
                      onInput={(e) => setAuthKey((e.target as HTMLInputElement).value)}
                    />
                    <button
                      class="btn sm"
                      onClick={async () => {
                        await api("/sidecar/auth/apikey", {
                          method: "POST",
                          body: JSON.stringify({ provider: dp.id, account: "default", key: authKey }),
                        });
                        notify(`Saved API key for ${dp.id}`);
                        discover(false);
                      }}
                    >
                      Save
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        {strategies.length > 0 && (
          <div style="margin-top:12px" class="muted mono">
            Active JS strategies: {strategies.map((s: any) => s.id).join(", ")}
          </div>
        )}
      </div>
    </>
  );
}

function WiringTab({ wiring, models, refresh, notify }: any) {
  const [gatewayUrl, setGatewayUrl] = useState("");
  const [model, setModel] = useState(models[0] ?? "");

  return (
    <>
      <h1>Agent Wiring</h1>
      <div class="card">
        <h2>Options</h2>
        <div class="form-grid">
          <div class="field">
            <label>Gateway URL (blank = local daemon)</label>
            <input
              value={gatewayUrl}
              onInput={(e) => setGatewayUrl((e.target as HTMLInputElement).value)}
              placeholder="http://127.0.0.1:8787 or https://gw.example.com"
            />
          </div>
          <div class="field">
            <label>Default Model</label>
            <select value={model} onChange={(e) => setModel((e.target as HTMLSelectElement).value)}>
              <option value="">(unchanged)</option>
              {models.map((m: string) => (
                <option value={m}>{m}</option>
              ))}
            </select>
          </div>
        </div>
      </div>

      <div class="card">
        <table>
          <thead>
            <tr>
              <th>Agent</th>
              <th>Installed</th>
              <th>State</th>
              <th>Gateway</th>
              <th>Config Path</th>
              <th>Actions</th>
            </tr>
          </thead>
          <tbody>
            {wiring.map((w: any) => (
              <tr>
                <td class="mono">{w.agent}</td>
                <td>
                  <StatusPill value={w.installed ? "yes" : "no"} />
                </td>
                <td>
                  <StatusPill value={w.state} />
                  {w.drift_reasons?.length > 0 && (
                    <div class="muted mono" style="font-size:11px;margin-top:3px">
                      {w.drift_reasons.join("; ")}
                    </div>
                  )}
                </td>
                <td class="mono muted">{w.gateway_url ?? "-"}</td>
                <td class="mono muted">{w.config_path}</td>
                <td class="row">
                  <button
                    class="btn sm primary"
                    onClick={async () => {
                      try {
                        await api(`/wiring/${w.agent}/connect`, {
                          method: "POST",
                          body: JSON.stringify({
                            gateway_url: gatewayUrl.trim() || undefined,
                            model: model || undefined,
                          }),
                        });
                        notify(`Connected ${w.agent}`);
                        refresh();
                      } catch (err: any) {
                        notify(String(err?.message ?? err), true);
                      }
                    }}
                  >
                    Connect
                  </button>
                  {w.state !== "disconnected" && (
                    <button
                      class="btn sm danger"
                      onClick={async () => {
                        try {
                          await api(`/wiring/${w.agent}/disconnect`, { method: "POST" });
                          notify(`Disconnected ${w.agent}`);
                          refresh();
                        } catch (err: any) {
                          notify(String(err?.message ?? err), true);
                        }
                      }}
                    >
                      Disconnect
                    </button>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}
