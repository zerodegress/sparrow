import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { api, getToken, setToken, subscribeEvents } from "./api";
import {
  type Lang,
  type Theme,
  loadLang,
  loadTheme,
  protocolLabel,
  saveLang,
  saveTheme,
  strategyDesc,
  strategyLabel,
  t,
} from "./i18n";
import {
  PROVIDER_PRESETS,
  type ProviderPreset,
  agentMeta,
  extractHost,
  formatDuration,
  humanizeGroupId,
  lookupProviderMeta,
} from "./presets";

type Tab = "agents" | "providers" | "routing" | "gateway" | "plugins" | "settings";

function SparrowLogo({ size = 18 }: { size?: number }) {
  return (
    <svg
      viewBox="0 0 24 24"
      width={size}
      height={size}
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <path d="M16 7h.01" />
      <path d="M3.4 18H12a8 8 0 0 0 8-8V7a4 4 0 0 0-7.28-2.3L2 20" />
      <path d="m20 7 2 .5-2 .5" />
      <path d="M10 18v3" />
      <path d="M14 17.75V21" />
    </svg>
  );
}

function ProviderBadge({ id, baseUrl = "", size = "" }: { id: string; baseUrl?: string; size?: "" | "sm" | "xs" }) {
  const meta = lookupProviderMeta(id, baseUrl);
  return (
    <span class={`badge-ic ${size}`} style={{ background: meta.color }}>
      {meta.glyph}
    </span>
  );
}

function AgentBadge({
  id,
  meta: override,
  size = "",
}: {
  id: string;
  meta?: { name?: string; description?: string; color?: string; glyph?: string };
  size?: "" | "sm" | "xs";
}) {
  const meta = agentMeta(id, override);
  return (
    <span class={`badge-ic ${size}`} style={{ background: meta.color }}>
      {meta.glyph}
    </span>
  );
}

function Switch({ checked, onToggle, title }: { checked: boolean; onToggle: () => void; title?: string }) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      title={title}
      class={`switch ${checked ? "on" : ""}`}
      onClick={(e) => {
        e.stopPropagation();
        onToggle();
      }}
    />
  );
}

function IconStack({ providers }: { providers: any[] }) {
  const shown = providers.slice(0, 3);
  return (
    <span class="ic-stack">
      {shown.map((p: any, i: number) => (
        <span class="disc" key={i}>
          <ProviderBadge id={p.id} baseUrl={p.base_url} size="xs" />
        </span>
      ))}
    </span>
  );
}

export function App() {
  const [lang, setLang] = useState<Lang>(() => loadLang());
  const [theme, setTheme] = useState<Theme>(() => {
    const th = loadTheme();
    document.documentElement.setAttribute("data-theme", th);
    return th;
  });

  const [authed, setAuthed] = useState(Boolean(getToken()));
  const [tokenInput, setTokenInput] = useState("");
  const [loginErr, setLoginErr] = useState("");
  const [tab, setTab] = useState<Tab>("agents");
  const [prevTab, setPrevTab] = useState<Tab>("agents");
  const [openAddPluginOnEnter, setOpenAddPluginOnEnter] = useState(false);
  const [toast, setToast] = useState<{ msg: string; err?: boolean } | null>(null);
  const [loading, setLoading] = useState(false);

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

  const tr = (k: Parameters<typeof t>[1]) => t(lang, k);

  const notify = (msg: string, err = false) => {
    setToast({ msg, err });
    setTimeout(() => setToast(null), 2800);
  };

  const toggleTheme = () => {
    const next: Theme = theme === "dark" ? "light" : "dark";
    setTheme(next);
    saveTheme(next);
  };

  const changeLang = (next: Lang) => {
    setLang(next);
    saveLang(next);
  };

  const refresh = async () => {
    setLoading(true);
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
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    refresh();
  }, []);

  useEffect(() => {
    if (!authed) return;
    return subscribeEvents((ev) => {
      setEvents((prev) => [ev, ...prev].slice(0, 80));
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
      setLoginErr(tr("login_err"));
    }
  };

  if (!authed) {
    return (
      <div class="login-wrap">
        <form class="login-card" onSubmit={submitLogin}>
          <div class="brand" style={{ marginBottom: "10px", fontSize: "16px" }}>
            <span class="brand-mark">
              <SparrowLogo size={20} />
            </span>
            <span>sparrow</span>
          </div>
          <p class="muted" style={{ marginBottom: "16px", fontSize: "12.5px" }}>
            {tr("login_desc")}
          </p>
          <div class="field" style={{ marginBottom: "14px" }}>
            <input
              class="input"
              type="password"
              placeholder="sp-admin-..."
              value={tokenInput}
              onInput={(e) => setTokenInput((e.target as HTMLInputElement).value)}
              autofocus
            />
          </div>
          {loginErr && (
            <div class="pill err" style={{ marginBottom: "12px" }}>
              {loginErr}
            </div>
          )}
          <button class="btn primary" style={{ width: "100%" }} type="submit">
            {tr("login_btn")}
          </button>
        </form>
      </div>
    );
  }

  const navItems: [Tab, string][] = [
    ["agents", tr("nav_agents")],
    ["providers", tr("nav_providers")],
    ["routing", tr("nav_routing")],
    ["gateway", tr("nav_gateway")],
    ["plugins", tr("nav_plugins")],
  ];

  const openTab = (next: Tab) => {
    if (next === "settings") {
      if (tab === "settings") {
        setTab(prevTab);
        return;
      }
      setPrevTab(tab);
      setTab("settings");
      return;
    }
    setTab(next);
  };

  return (
    <div class="shell">
      <header class="top">
        <div class="brand">
          <span class="brand-mark">
            <SparrowLogo size={18} />
          </span>
          <span>sparrow</span>
          <span class={`status-dot ${status ? "ok" : "warn"}`} title={status?.listen || "connecting"} />
        </div>

        <nav class="seg" aria-label="Main navigation">
          {navItems.map(([id, label]) => (
            <button type="button" class={tab === id ? "on" : ""} onClick={() => openTab(id)}>
              {label}
            </button>
          ))}
        </nav>

        <div class="top-actions">
          <button type="button" class="icon-btn" title={tr("refresh")} onClick={() => refresh()}>
            <svg
              viewBox="0 0 16 16"
              width="14"
              height="14"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              stroke-linecap="round"
              stroke-linejoin="round"
              style={loading ? { opacity: 0.5 } : undefined}
            >
              <path d="M13.5 8a5.5 5.5 0 1 1-1.6-3.9M13.5 2v3h-3" />
            </svg>
          </button>
          <button type="button" class="icon-btn" title={tr("toggle_theme")} onClick={toggleTheme}>
            {theme === "dark" ? (
              <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round">
                <circle cx="8" cy="8" r="3" />
                <path d="M8 1.5v1.5M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1.1 1.1M11.5 11.5l1.1 1.1M12.6 3.4l-1.1 1.1M4.5 11.5l-1.1 1.1" />
              </svg>
            ) : (
              <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">
                <path d="M13.5 9.8A5.5 5.5 0 0 1 6.2 2.5a5.5 5.5 0 1 0 7.3 7.3Z" />
              </svg>
            )}
          </button>
          <button
            type="button"
            class={`icon-btn ${tab === "settings" ? "on" : ""}`}
            title={tr("settings")}
            onClick={() => openTab("settings")}
          >
            <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">
              <circle cx="12" cy="12" r="3" />
              <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.604.852.997 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z" />
            </svg>
          </button>
        </div>
      </header>

      <main class="page">
        {tab === "agents" && (
          <AgentsView
            wiring={wiring}
            providers={providers}
            groups={groups}
            models={models}
            lang={lang}
            refresh={refresh}
            notify={notify}
            onAddAgentPlugin={() => {
              setOpenAddPluginOnEnter(true);
              setTab("plugins");
            }}
          />
        )}
        {tab === "providers" && (
          <ProvidersView
            providers={providers}
            accounts={accounts}
            wiring={wiring}
            lang={lang}
            refresh={refresh}
            notify={notify}
          />
        )}
        {tab === "routing" && (
          <RoutingView
            status={status}
            groups={groups}
            providers={providers}
            accounts={accounts}
            strategies={strategies}
            wiring={wiring}
            events={events}
            lang={lang}
            refresh={refresh}
            notify={notify}
          />
        )}
        {tab === "gateway" && (
          <GatewayView status={status} models={models} events={events} lang={lang} notify={notify} />
        )}
        {tab === "plugins" && (
          <PluginsView
            plugins={plugins}
            strategies={strategies}
            sidecar={sidecar}
            lang={lang}
            refresh={refresh}
            notify={notify}
            initialShowAdd={openAddPluginOnEnter}
            onConsumedShowAdd={() => setOpenAddPluginOnEnter(false)}
          />
        )}
        {tab === "settings" && (
          <SettingsView
            status={status}
            theme={theme}
            lang={lang}
            onTheme={toggleTheme}
            onLang={changeLang}
            onBack={() => setTab(prevTab)}
            onSignOut={() => {
              setToken("");
              setAuthed(false);
            }}
            refresh={refresh}
            notify={notify}
          />
        )}
      </main>

      {toast && <div class={`toast ${toast.err ? "err" : ""}`}>{toast.msg}</div>}
    </div>
  );
}

/* ============================================================================
 * 1. Agents View (Magpie agents-zh-dark.png + picker-dark.png)
 * ========================================================================== */

function ModelPicker({
  value,
  providers,
  groups,
  lang,
  onPick,
}: {
  value: string;
  providers: any[];
  groups: any[];
  lang: Lang;
  onPick: (model: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const wrapRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const handler = (e: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", handler);
    return () => document.removeEventListener("mousedown", handler);
  }, [open]);

  const tr = (k: Parameters<typeof t>[1]) => t(lang, k);
  const q = query.trim().toLowerCase();

  const currentParts = useMemo(() => {
    if (!value) return null;
    if (value.startsWith("group/")) {
      const gid = value.slice(6);
      const grp = groups.find((g: any) => g.id === gid);
      const firstProv = grp?.members?.[0]?.provider ?? "group";
      return { isGroup: true, provId: firstProv, label: value };
    }
    const slash = value.indexOf("/");
    if (slash > 0) {
      return { isGroup: false, provId: value.slice(0, slash), label: value.slice(slash + 1) };
    }
    return { isGroup: false, provId: "custom", label: value };
  }, [value, groups]);

  const matchedGroups = groups.filter(
    (g: any) => !q || g.id.toLowerCase().includes(q) || `group/${g.id}`.toLowerCase().includes(q),
  );

  const matchedProviders = providers
    .map((p: any) => ({
      provider: p,
      models: (p.models ?? []).filter(
        (m: string) => !q || m.toLowerCase().includes(q) || p.id.toLowerCase().includes(q) || `${p.id}/${m}`.toLowerCase().includes(q),
      ),
    }))
    .filter((entry) => entry.models.length > 0);

  return (
    <div class="picker-wrap" ref={wrapRef}>
      <button type="button" class="model-btn" onClick={() => setOpen((o) => !o)}>
        {currentParts ? (
          <>
            <ProviderBadge id={currentParts.provId} size="xs" />
            <span class="model-btn-label">{currentParts.label}</span>
          </>
        ) : (
          <span class="model-btn-label muted">{tr("pick_model")}</span>
        )}
        <span class="faint" style={{ fontSize: "10px" }}>
          ▾
        </span>
      </button>

      {open && (
        <div class="picker-pop">
          <div class="picker-search">
            <svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.5" style={{ color: "var(--faint)", flex: "none" }}>
              <circle cx="7" cy="7" r="4.25" />
              <path d="m10.25 10.25 3.25 3.25" stroke-linecap="round" />
            </svg>
            <input
              autoFocus
              placeholder={tr("pick_search")}
              value={query}
              onInput={(e) => setQuery((e.target as HTMLInputElement).value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && query.trim()) {
                  onPick(query.trim());
                  setOpen(false);
                  setQuery("");
                }
                if (e.key === "Escape") setOpen(false);
              }}
            />
          </div>
          <div class="picker-list">
            {!q && (
              <button
                type="button"
                class={`picker-opt ${!value ? "selected" : ""}`}
                onClick={() => {
                  onPick("");
                  setOpen(false);
                }}
              >
                <span class="badge-ic xs" style={{ background: "var(--pill)", color: "var(--muted)" }}>
                  —
                </span>
                <div class="picker-opt-main">
                  <div class="picker-opt-name">{tr("use_default")}</div>
                  <div class="picker-opt-sub">{tr("use_default_desc")}</div>
                </div>
                {!value && <span style={{ color: "var(--accent)" }}>✓</span>}
              </button>
            )}

            {matchedGroups.length > 0 && (
              <>
                <div class="picker-group-label">{tr("group_section")}</div>
                {matchedGroups.map((g: any) => {
                  const full = `group/${g.id}`;
                  const memProvs = (g.members ?? []).map((m: any) => ({ id: m.provider }));
                  return (
                    <button
                      type="button"
                      key={full}
                      class={`picker-opt ${value === full ? "selected" : ""}`}
                      onClick={() => {
                        onPick(full);
                        setOpen(false);
                        setQuery("");
                      }}
                    >
                      <IconStack providers={memProvs.length ? memProvs : [{ id: "group" }]} />
                      <div class="picker-opt-main">
                        <div class="picker-opt-name">{humanizeGroupId(g.id)}</div>
                        <div class="picker-opt-sub mono">
                          {full} · {strategyLabel(g.strategy, lang)}
                        </div>
                      </div>
                      {value === full && <span style={{ color: "var(--accent)" }}>✓</span>}
                    </button>
                  );
                })}
              </>
            )}

            {matchedProviders.map(({ provider, models }) => {
              const meta = lookupProviderMeta(provider.id, provider.base_url);
              return (
                <div key={provider.id}>
                  <div class="picker-group-label">{meta.name}</div>
                  {models.map((m: string) => {
                    const full = `${provider.id}/${m}`;
                    return (
                      <button
                        type="button"
                        key={full}
                        class={`picker-opt ${value === full ? "selected" : ""}`}
                        onClick={() => {
                          onPick(full);
                          setOpen(false);
                          setQuery("");
                        }}
                      >
                        <ProviderBadge id={provider.id} baseUrl={provider.base_url} size="xs" />
                        <div class="picker-opt-main">
                          <div class="picker-opt-name">{m}</div>
                          <div class="picker-opt-sub">{meta.name} · via sparrow</div>
                        </div>
                        {value === full && <span style={{ color: "var(--accent)" }}>✓</span>}
                      </button>
                    );
                  })}
                </div>
              );
            })}

            {q && matchedGroups.length === 0 && matchedProviders.length === 0 && (
              <button
                type="button"
                class="picker-opt"
                onClick={() => {
                  onPick(query.trim());
                  setOpen(false);
                  setQuery("");
                }}
              >
                <ProviderBadge id="custom" size="xs" />
                <div class="picker-opt-main">
                  <div class="picker-opt-name mono">{query.trim()}</div>
                  <div class="picker-opt-sub">Enter</div>
                </div>
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

function AgentsView({ wiring, providers, groups, models, lang, refresh, notify, onAddAgentPlugin }: any) {
  const [gwOverride, setGwOverride] = useState("");
  const [showRemote, setShowRemote] = useState(false);
  const [draftModels, setDraftModels] = useState<Record<string, string>>({});
  const tr = (k: Parameters<typeof t>[1]) => t(lang, k);

  const connect = async (agent: string, model: string, metaName?: string) => {
    try {
      await api(`/wiring/${agent}/connect`, {
        method: "POST",
        body: JSON.stringify({
          gateway_url: gwOverride.trim() || null,
          model: model || null,
        }),
      });
      notify(`${metaName || agentMeta(agent).name} ${tr("agent_connected_toast")}`);
      await refresh();
    } catch (e: any) {
      notify(String(e?.message ?? e), true);
    }
  };

  const disconnect = async (agent: string, metaName?: string) => {
    try {
      await api(`/wiring/${agent}/disconnect`, { method: "POST" });
      notify(`${metaName || agentMeta(agent).name} ${tr("agent_disconnected_toast")}`);
      await refresh();
    } catch (e: any) {
      notify(String(e?.message ?? e), true);
    }
  };

  return (
    <>
      <p class="lead">{tr("agents_lead")}</p>

      <div class="list">
        {wiring.length === 0 && <div class="empty-box">{tr("empty")}</div>}
        {wiring.map((w: any) => {
          const meta = agentMeta(w.agent, w);
          const isConnected = w.state === "connected";
          const isDrifted = w.state === "drifted";
          const selectedModel = draftModels[w.agent] ?? w.model ?? "";
          const stateClass = isConnected ? "ok" : isDrifted ? "warn" : "";
          const stateText = isConnected
            ? tr("connected")
            : isDrifted
              ? tr("drifted")
              : w.installed
                ? tr("disconnected")
                : tr("not_installed");
          const desc = lang === "zh" ? meta.desc_zh : meta.desc_en;

          return (
            <div class="list-item" key={w.agent}>
              <div class="row">
                <AgentBadge id={w.agent} meta={w} />
                <div class="who">
                  <div class="who-title">
                    <span>{meta.name}</span>
                    {w.plugin && (
                      <span class="pill accent">{lang === "zh" ? "插件" : "Plugin"}</span>
                    )}
                  </div>
                  <div class={`who-sub ${stateClass}`} title={w.config_path}>
                    <span class={`status-dot ${stateClass}`} />
                    <span>{stateText}</span>
                    <span class="sub-desc">· {isDrifted && w.drift_reasons?.length ? w.drift_reasons.join(", ") : desc}</span>
                  </div>
                </div>

                {isDrifted && (
                  <button type="button" class="btn sm" onClick={() => connect(w.agent, selectedModel, meta.name)}>
                    {tr("repair")}
                  </button>
                )}

                <span class="muted" style={{ fontSize: "12px", whiteSpace: "nowrap" }}>
                  {tr("models_count")} {models.length} ›
                </span>

                <ModelPicker
                  value={selectedModel}
                  providers={providers}
                  groups={groups}
                  lang={lang}
                  onPick={async (m) => {
                    setDraftModels((prev) => ({ ...prev, [w.agent]: m }));
                    if (isConnected || isDrifted) {
                      await connect(w.agent, m, meta.name);
                      notify(`${meta.name} ${tr("agent_model_updated")} ${m || tr("use_default")}`);
                    }
                  }}
                />

                <Switch
                  checked={isConnected || isDrifted}
                  title={isConnected ? tr("disconnected") : tr("connected")}
                  onToggle={() => {
                    if (isConnected || isDrifted) disconnect(w.agent, meta.name);
                    else connect(w.agent, selectedModel, meta.name);
                  }}
                />
              </div>
            </div>
          );
        })}
      </div>

      <div style={{ marginTop: "12px", paddingLeft: "4px", display: "flex", alignItems: "center", gap: "18px", flexWrap: "wrap" }}>
        <button type="button" class="text-link" onClick={onAddAgentPlugin}>
          {lang === "zh" ? "＋ 通过插件添加 Agent" : "＋ Add Agent via plugin"}
        </button>
        <button type="button" class="text-link" onClick={() => setShowRemote((v) => !v)}>
          {showRemote ? "▾" : "▸"} {tr("remote_override")}
        </button>
      </div>
      {showRemote && (
        <div style={{ maxWidth: "460px", marginTop: "6px", paddingLeft: "4px" }}>
          <input
            class="input mono"
            placeholder={tr("remote_override_ph")}
            value={gwOverride}
            onInput={(e) => setGwOverride((e.target as HTMLInputElement).value)}
          />
        </div>
      )}
    </>
  );
}

/* ============================================================================
 * 2. Providers View (Magpie providers-dark.png + add-zh-dark.png)
 * ========================================================================== */

function ProvidersView({ providers, accounts, wiring, lang, refresh, notify }: any) {
  const [expanded, setExpanded] = useState<string | null>(null);
  const [showCatalog, setShowCatalog] = useState(false);
  const [catalogQuery, setCatalogQuery] = useState("");
  const [pickedPreset, setPickedPreset] = useState<ProviderPreset | null>(null);
  const tr = (k: Parameters<typeof t>[1]) => t(lang, k);

  const configuredIds = useMemo(() => new Set(providers.map((p: any) => p.id.toLowerCase())), [providers]);

  const agentsUsing = (providerId: string) =>
    wiring.filter((w: any) => w.state === "connected" && typeof w.model === "string" && w.model.startsWith(`${providerId}/`));

  const providerHealth = (p: any) => {
    if (!p.enabled) {
      return { cls: "err", text: tr("disabled") };
    }
    const runtimes = accounts.filter((a: any) => a.provider === p.id);
    const cooling = runtimes.find((a: any) => a.status === "cooldown");
    if (cooling) {
      return { cls: "warn", text: `${tr("cooldown")} ${cooling.cooldown_remaining_secs}s` };
    }
    if ((p.accounts?.length ?? 0) > 1) {
      const ready = runtimes.filter((a: any) => a.status === "ready").length;
      return { cls: ready > 0 ? "ok" : "warn", text: `${ready}/${p.accounts.length} ${tr("ready")}` };
    }
    if (p.plugin) {
      return { cls: "ok", text: tr("plugin_provider") };
    }
    return { cls: "ok", text: tr("ready") };
  };

  if (showCatalog) {
    if (pickedPreset) {
      return (
        <AddPresetSheet
          preset={pickedPreset}
          lang={lang}
          onBack={() => setPickedPreset(null)}
          onCancel={() => {
            setPickedPreset(null);
            setShowCatalog(false);
          }}
          onAdded={async () => {
            setPickedPreset(null);
            setShowCatalog(false);
            notify(tr("provider_added"));
            await refresh();
          }}
          notify={notify}
        />
      );
    }

    const q = catalogQuery.trim().toLowerCase();
    const filterCat = (cat: ProviderPreset["category"]) =>
      PROVIDER_PRESETS.filter(
        (p) => p.category === cat && (!q || p.name.toLowerCase().includes(q) || p.id.toLowerCase().includes(q) || p.host.toLowerCase().includes(q)),
      );

    const groups: [string, ProviderPreset[]][] = [
      [tr("cat_provider"), filterCat("provider")],
      [tr("cat_relay"), filterCat("relay")],
      [tr("cat_local"), filterCat("local")],
    ];

    return (
      <>
        <div class="catalog-head">
          <h2>{tr("add_provider").replace("＋ ", "")}</h2>
          <input
            class="input"
            style={{ width: "220px" }}
            placeholder={tr("find_provider")}
            value={catalogQuery}
            onInput={(e) => setCatalogQuery((e.target as HTMLInputElement).value)}
            autoFocus
          />
          <button
            type="button"
            class="btn ghost"
            onClick={() => {
              setShowCatalog(false);
              setCatalogQuery("");
            }}
          >
            {tr("close")}
          </button>
        </div>

        {groups.map(
          ([title, items]) =>
            items.length > 0 && (
              <div class="catalog-section" key={title}>
                <div class="catalog-label">{title}</div>
                <div class="catalog-grid">
                  {items.map((preset) => {
                    const exists = preset.id !== "custom" && configuredIds.has(preset.id);
                    const sub = (lang === "zh" ? preset.note_zh : preset.note_en) ?? preset.host;
                    return (
                      <button
                        type="button"
                        key={preset.id}
                        class={`preset-card ${preset.id === "custom" ? "dashed" : ""}`}
                        onClick={() => setPickedPreset(preset)}
                      >
                        <span class="badge-ic" style={{ background: preset.color }}>
                          {preset.glyph}
                        </span>
                        <div class="preset-info">
                          <div class="preset-name">{preset.name}</div>
                          <div class="preset-host">{sub}</div>
                        </div>
                        {exists && <span style={{ color: "var(--green)", fontSize: "13px" }}>✓</span>}
                      </button>
                    );
                  })}
                </div>
              </div>
            ),
        )}
      </>
    );
  }

  return (
    <>
      <div class="list">
        {providers.length === 0 && <div class="empty-box">{tr("no_providers")}</div>}
        {providers.map((p: any) => {
          const meta = lookupProviderMeta(p.id, p.base_url);
          const health = providerHealth(p);
          const used = agentsUsing(p.id);
          const isOpen = expanded === p.id;
          return (
            <div class="list-item" key={p.id}>
              <div class="row clickable" onClick={() => setExpanded(isOpen ? null : p.id)}>
                <ProviderBadge id={p.id} baseUrl={p.base_url} />
                <div class="who">
                  <div class="who-title">
                    <span>{meta.name}</span>
                    {p.plugin && <span class="pill accent">{tr("plugin_provider")}</span>}
                  </div>
                  <div class="who-sub">
                    <span>{meta.host}</span>
                    <span>·</span>
                    <span>
                      {p.models?.length ?? 0} {tr("models_count")}
                    </span>
                    {(p.accounts?.length ?? 0) > 1 && (
                      <>
                        <span>·</span>
                        <span>
                          {p.accounts.length} {tr("accounts_count")}
                        </span>
                      </>
                    )}
                  </div>
                </div>

                {used.length > 0 && (
                  <div class="row-actions">
                    {used.map((u: any) => (
                      <span title={agentMeta(u.agent).name} key={u.agent}>
                        <AgentBadge id={u.agent} size="sm" />
                      </span>
                    ))}
                  </div>
                )}

                <span class={`who-sub ${health.cls}`} style={{ marginTop: 0, flex: "none" }}>
                  <span class={`status-dot ${health.cls}`} />
                  <span class="mono">{health.text}</span>
                </span>
                <span class="chevron">{isOpen ? "⌄" : "›"}</span>
              </div>

              {isOpen && (
                <ProviderEditor
                  provider={p}
                  runtimes={accounts.filter((a: any) => a.provider === p.id)}
                  lang={lang}
                  onSaved={async () => {
                    notify(tr("provider_saved"));
                    await refresh();
                  }}
                  onDeleted={async () => {
                    setExpanded(null);
                    notify(tr("provider_deleted"));
                    await refresh();
                  }}
                  refresh={refresh}
                  notify={notify}
                />
              )}
            </div>
          );
        })}
      </div>

      <div style={{ marginTop: "10px", paddingLeft: "4px" }}>
        <button type="button" class="text-link" onClick={() => setShowCatalog(true)}>
          {tr("add_provider")}
        </button>
      </div>
    </>
  );
}

function AddPresetSheet({ preset, lang, onBack, onCancel, onAdded, notify }: any) {
  const [id, setId] = useState(preset.id === "custom" ? "" : preset.id);
  const [protocol, setProtocol] = useState(preset.protocol);
  const [baseUrl, setBaseUrl] = useState(preset.base_url);
  const [apiKey, setApiKey] = useState("");
  const [modelsList, setModelsList] = useState<string[]>(preset.default_models ?? []);
  const [newModel, setNewModel] = useState("");
  const [saving, setSaving] = useState(false);
  const tr = (k: Parameters<typeof t>[1]) => t(lang, k);

  const addModel = () => {
    const m = newModel.trim();
    if (m && !modelsList.includes(m)) setModelsList([...modelsList, m]);
    setNewModel("");
  };

  const submit = async (e: Event) => {
    e.preventDefault();
    if (!id.trim()) return;
    setSaving(true);
    try {
      await api("/providers", {
        method: "POST",
        body: JSON.stringify({
          id: id.trim(),
          protocol,
          base_url: baseUrl.trim(),
          models: modelsList,
          account_strategy: "order",
          cooldown_secs: 60,
          enabled: true,
          accounts: [{ id: "main", api_key: apiKey.trim(), weight: 1, enabled: true }],
        }),
      });
      await onAdded();
    } catch (err: any) {
      notify(String(err?.message ?? err), true);
    } finally {
      setSaving(false);
    }
  };

  return (
    <div class="sheet-card" style={{ marginTop: 0 }}>
      <div class="sheet-head">
        <span class="badge-ic" style={{ background: preset.color }}>
          {preset.glyph}
        </span>
        <h3>{preset.name}</h3>
        <button type="button" class="btn ghost sm" onClick={onBack}>
          ← {tr("back")}
        </button>
        <button type="button" class="btn ghost sm" onClick={onCancel}>
          {tr("close")}
        </button>
      </div>

      <form onSubmit={submit}>
        <div class="form-grid">
          <div class="field">
            <label>{tr("provider_id")}</label>
            <input class="input mono" required value={id} onInput={(e) => setId((e.target as HTMLInputElement).value)} placeholder="openai" />
          </div>
          <div class="field">
            <label>{tr("protocol")}</label>
            <select class="select" value={protocol} onChange={(e) => setProtocol((e.target as HTMLSelectElement).value)}>
              <option value="openai_chat">{protocolLabel("openai_chat")}</option>
              <option value="openai_responses">{protocolLabel("openai_responses")}</option>
              <option value="anthropic">{protocolLabel("anthropic")}</option>
              <option value="gemini">{protocolLabel("gemini")}</option>
            </select>
          </div>
          <div class="field" style={{ gridColumn: "1 / -1" }}>
            <label>{tr("base_url")}</label>
            <input class="input mono" required value={baseUrl} onInput={(e) => setBaseUrl((e.target as HTMLInputElement).value)} />
          </div>
          <div class="field" style={{ gridColumn: "1 / -1" }}>
            <label>API Key</label>
            <input
              class="input mono"
              type="password"
              value={apiKey}
              onInput={(e) => setApiKey((e.target as HTMLInputElement).value)}
              placeholder={preset.requires_key ? tr("api_key_ph") : tr("key_optional")}
              autoFocus
            />
          </div>
          <div class="field" style={{ gridColumn: "1 / -1" }}>
            <label>
              {tr("models_label")} <span class="faint">· {tr("first_models_hint")}</span>
            </label>
            <div class="chips" style={{ marginBottom: "6px" }}>
              {modelsList.map((m) => (
                <span class="chip" key={m}>
                  {m}
                  <button type="button" onClick={() => setModelsList(modelsList.filter((x) => x !== m))}>
                    ×
                  </button>
                </span>
              ))}
            </div>
            <div style={{ display: "flex", gap: "8px" }}>
              <input
                class="input mono"
                value={newModel}
                placeholder={tr("add_model_ph")}
                onInput={(e) => setNewModel((e.target as HTMLInputElement).value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    addModel();
                  }
                }}
              />
              <button type="button" class="btn" onClick={addModel}>
                {tr("add")}
              </button>
            </div>
          </div>
        </div>
        <div class="row-actions" style={{ justifyContent: "flex-end" }}>
          <button type="button" class="btn ghost" onClick={onCancel}>
            {tr("cancel")}
          </button>
          <button type="submit" class="btn primary" disabled={saving || !id.trim()}>
            {tr("add")}
          </button>
        </div>
      </form>
    </div>
  );
}

function ProviderEditor({ provider, runtimes, lang, onSaved, onDeleted, refresh, notify }: any) {
  const [baseUrl, setBaseUrl] = useState(provider.base_url);
  const [protocol, setProtocol] = useState(provider.protocol);
  const [strategy, setStrategy] = useState(provider.account_strategy || "order");
  const [modelsList, setModelsList] = useState<string[]>(provider.models ?? []);
  const [newModel, setNewModel] = useState("");
  const [accts, setAccts] = useState<any[]>(() =>
    (provider.accounts ?? []).map((a: any) => ({
      id: a.id,
      weight: a.weight ?? 1,
      enabled: a.enabled ?? true,
      has_existing_key: Boolean(a.api_key),
      new_key: "",
    })),
  );
  const [newAccId, setNewAccId] = useState("");
  const [newAccKey, setNewAccKey] = useState("");
  const [testing, setTesting] = useState(false);
  const [testRes, setTestRes] = useState<any>(null);
  const tr = (k: Parameters<typeof t>[1]) => t(lang, k);

  const addModel = () => {
    const m = newModel.trim();
    if (m && !modelsList.includes(m)) setModelsList([...modelsList, m]);
    setNewModel("");
  };

  const addAccount = () => {
    const aid = newAccId.trim() || `acct-${accts.length + 1}`;
    if (accts.some((a) => a.id === aid)) return;
    setAccts([...accts, { id: aid, weight: 1, enabled: true, has_existing_key: false, new_key: newAccKey.trim() }]);
    setNewAccId("");
    setNewAccKey("");
  };

  const save = async () => {
    try {
      await api(`/providers/${provider.id}`, {
        method: "PUT",
        body: JSON.stringify({
          ...provider,
          protocol,
          base_url: baseUrl.trim(),
          account_strategy: strategy,
          models: modelsList,
          accounts: accts.map((a) => ({
            id: a.id,
            api_key: a.new_key.trim() ? a.new_key.trim() : a.has_existing_key ? "****" : "",
            weight: a.weight,
            enabled: a.enabled,
          })),
        }),
      });
      await onSaved();
    } catch (e: any) {
      notify(String(e?.message ?? e), true);
    }
  };

  const test = async () => {
    const firstModel = modelsList[0];
    if (!firstModel) return;
    setTesting(true);
    setTestRes(null);
    try {
      const res = await api("/test", {
        method: "POST",
        body: JSON.stringify({ model: `${provider.id}/${firstModel}`, prompt: "Reply with ok." }),
      });
      setTestRes(res);
    } catch (e: any) {
      notify(String(e?.message ?? e), true);
    } finally {
      setTesting(false);
    }
  };

  return (
    <div class="row-editor">
      <div class="form-grid">
        <div class="field">
          <label>{tr("protocol")}</label>
          <select class="select" value={protocol} onChange={(e) => setProtocol((e.target as HTMLSelectElement).value)}>
            <option value="openai_chat">{protocolLabel("openai_chat")}</option>
            <option value="openai_responses">{protocolLabel("openai_responses")}</option>
            <option value="anthropic">{protocolLabel("anthropic")}</option>
            <option value="gemini">{protocolLabel("gemini")}</option>
          </select>
        </div>
        <div class="field">
          <label>{tr("account_strategy")}</label>
          <select class="select" value={strategy} onChange={(e) => setStrategy((e.target as HTMLSelectElement).value)}>
            {["order", "rotate", "weight", "usage"].map((s) => (
              <option value={s}>{strategyLabel(s, lang)}</option>
            ))}
          </select>
        </div>
        <div class="field" style={{ gridColumn: "1 / -1" }}>
          <label>{tr("base_url")}</label>
          <input class="input mono" value={baseUrl} onInput={(e) => setBaseUrl((e.target as HTMLInputElement).value)} />
        </div>
      </div>

      <div class="field" style={{ marginBottom: "14px" }}>
        <label>{tr("models_label")}</label>
        <div class="chips" style={{ marginBottom: "6px" }}>
          {modelsList.map((m) => (
            <span class="chip" key={m}>
              {m}
              <button type="button" onClick={() => setModelsList(modelsList.filter((x) => x !== m))}>
                ×
              </button>
            </span>
          ))}
        </div>
        <div style={{ display: "flex", gap: "8px", maxWidth: "420px" }}>
          <input
            class="input mono"
            placeholder={tr("add_model_ph")}
            value={newModel}
            onInput={(e) => setNewModel((e.target as HTMLInputElement).value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                addModel();
              }
            }}
          />
          <button type="button" class="btn sm" onClick={addModel}>
            {tr("add")}
          </button>
        </div>
      </div>

      <div class="field" style={{ marginBottom: "14px" }}>
        <label>{tr("accounts_label")}</label>
        {accts.map((a, idx) => {
          const rt = runtimes.find((r: any) => r.account === a.id);
          const isCool = rt?.status === "cooldown";
          return (
            <div class="acc-row" key={a.id}>
              <span class={`status-dot ${isCool ? "warn" : "ok"}`} />
              <span class="mono" style={{ minWidth: "90px", fontWeight: 600 }}>
                {a.id}
              </span>
              <input
                class="input mono"
                style={{ flex: 1 }}
                type="password"
                value={a.new_key}
                placeholder={a.has_existing_key ? tr("key_configured_keep_ph") : tr("api_key_ph")}
                onInput={(e) => {
                  const val = (e.target as HTMLInputElement).value;
                  setAccts(accts.map((x, i) => (i === idx ? { ...x, new_key: val } : x)));
                }}
              />
              {rt && (
                <span class="faint mono" style={{ fontSize: "11px" }}>
                  {rt.requests} req / {rt.failures} err
                </span>
              )}
              {isCool && (
                <button
                  type="button"
                  class="btn sm"
                  onClick={async () => {
                    await api(`/accounts/${provider.id}/${a.id}/reset`, { method: "POST" });
                    notify(tr("cooldown_reset"));
                    refresh();
                  }}
                >
                  {tr("reset_cooldown")}
                </button>
              )}
              {accts.length > 1 && (
                <button type="button" class="btn ghost sm" onClick={() => setAccts(accts.filter((_, i) => i !== idx))}>
                  ×
                </button>
              )}
            </div>
          );
        })}

        <div style={{ display: "flex", gap: "8px", marginTop: "6px" }}>
          <input
            class="input mono"
            style={{ width: "130px" }}
            placeholder={tr("account_id_ph")}
            value={newAccId}
            onInput={(e) => setNewAccId((e.target as HTMLInputElement).value)}
          />
          <input
            class="input mono"
            style={{ flex: 1 }}
            type="password"
            placeholder={tr("api_key_ph")}
            value={newAccKey}
            onInput={(e) => setNewAccKey((e.target as HTMLInputElement).value)}
          />
          <button type="button" class="btn sm" onClick={addAccount}>
            {tr("add_account")}
          </button>
        </div>
      </div>

      {testRes && (
        <div style={{ marginBottom: "12px", fontSize: "12px" }} class="mono">
          <span class={`pill ${testRes.ok ? "ok" : "err"}`}>{testRes.ok ? "OK" : "ERR"}</span>{" "}
          {testRes.status} · {testRes.latency_ms}ms · {testRes.preview ?? testRes.error}
        </div>
      )}

      <div class="row-actions" style={{ justifyContent: "space-between" }}>
        <div class="row-actions">
          <button
            type="button"
            class="btn danger sm"
            onClick={async () => {
              try {
                await api(`/providers/${provider.id}`, { method: "DELETE" });
                await onDeleted();
              } catch (e: any) {
                notify(String(e?.message ?? e), true);
              }
            }}
          >
            {tr("delete")}
          </button>
        </div>
        <div class="row-actions">
          <button type="button" class="btn sm" disabled={testing || modelsList.length === 0} onClick={test}>
            {testing ? tr("testing") : tr("test_conn")}
          </button>
          <button type="button" class="btn primary sm" onClick={save}>
            {tr("save")}
          </button>
        </div>
      </div>
    </div>
  );
}

/* ============================================================================
 * 3. Routing View (Magpie routing-zh-dark.png)
 * ========================================================================== */

function RoutingView({ status, groups, providers, accounts, strategies, wiring, events, lang, refresh, notify }: any) {
  const [activeId, setActiveId] = useState<string>(groups[0]?.id ?? "");
  const [candidates, setCandidates] = useState<any[]>([]);
  const [editingGroup, setEditingGroup] = useState<any | null>(null);
  const tr = (k: Parameters<typeof t>[1]) => t(lang, k);

  useEffect(() => {
    if (!activeId && groups.length > 0) setActiveId(groups[0].id);
    if (activeId && !groups.some((g: any) => g.id === activeId)) {
      setActiveId(groups[0]?.id ?? "");
    }
  }, [groups]);

  useEffect(() => {
    if (!activeId) {
      setCandidates([]);
      return;
    }
    api(`/route/group/${activeId}`)
      .then((res) => setCandidates(Array.isArray(res) ? res : []))
      .catch(() => setCandidates([]));
  }, [activeId, groups, accounts]);

  const activeGroup = groups.find((g: any) => g.id === activeId);
  const connectedAgents = wiring.filter((w: any) => w.state === "connected");
  const allStrategies = ["order", "rotate", "weight", "usage", ...strategies.map((s: any) => s.id)];

  const failovers = events.reduce((acc: number, e: any) => acc + (e.failed_before?.length ?? 0), 0);
  const lastLatency = events[0]?.ms;
  const lastEvent = events[0];

  const candidateList = candidates.length
    ? candidates
    : (activeGroup?.members ?? []).map((m: any) => ({
        provider: m.provider,
        account: "main",
        model: m.model,
      }));

  return (
    <>
      <div class="rt-header">
        <div class="rt-title-line">
          <span style={{ color: "var(--fg)", fontWeight: 600 }}>{tr("rt_badge")}</span>
          <span class="status-dot ok" />
          <span>{tr("rt_live")}</span>
        </div>
        {groups.length > 1 && (
          <div class="row-actions">
            {groups.map((g: any) => (
              <button
                type="button"
                key={g.id}
                class={`btn sm ${activeId === g.id ? "primary" : "ghost"}`}
                onClick={() => setActiveId(g.id)}
              >
                {humanizeGroupId(g.id)}
              </button>
            ))}
          </div>
        )}
      </div>

      {activeGroup && (
        <div class="rt-canvas-card">
          <div style={{ display: "flex", alignItems: "center", gap: "8px", marginBottom: "6px" }}>
            <strong style={{ fontSize: "13.5px" }}>{humanizeGroupId(activeGroup.id)}</strong>
            <span class="muted mono">group/{activeGroup.id}</span>
            <span class="pill">{strategyLabel(activeGroup.strategy, lang)}</span>
          </div>
          <div class="rt-desc">{strategyDesc(activeGroup.strategy, lang)}</div>

          <div class="rt-flow">
            {/* Simple decorative SVG connector lines */}
            <svg class="rt-svg" viewBox="0 0 900 220" preserveAspectRatio="none" aria-hidden="true">
              {(connectedAgents.length ? connectedAgents : [null]).map((_: any, i: number, arr: any[]) => {
                const y1 = ((i + 1) / (arr.length + 1)) * 220;
                return (
                  <path
                    key={`l-${i}`}
                    d={`M 188 ${y1} C 260 ${y1}, 250 110, 324 110`}
                    stroke="var(--line)"
                    stroke-width="1.6"
                    stroke-dasharray="4 4"
                    fill="none"
                  />
                );
              })}
              {candidateList.slice(0, 6).map((_: any, i: number, arr: any[]) => {
                const y2 = ((i + 1) / (arr.length + 1)) * 220;
                const first = i === 0;
                return (
                  <path
                    key={`r-${i}`}
                    d={`M 460 110 C 510 110, 500 ${y2}, 540 ${y2}`}
                    stroke={first ? "var(--fg)" : "var(--line)"}
                    stroke-opacity={first ? 0.55 : 0.9}
                    stroke-width={first ? 1.8 : 1.4}
                    stroke-dasharray={first ? undefined : "4 4"}
                    fill="none"
                  />
                );
              })}
            </svg>

            {/* Left Column: Agents */}
            <div class="rt-col">
              {connectedAgents.length > 0 ? (
                connectedAgents.map((w: any) => (
                  <div class="rt-agent-node" key={w.agent}>
                    <div class="nm">
                      <AgentBadge id={w.agent} size="xs" />
                      <span>{agentMeta(w.agent).name}</span>
                    </div>
                    <div class="md">{w.model || "default"}</div>
                  </div>
                ))
              ) : (
                <div class="rt-agent-node">
                  <div class="nm muted">Agents</div>
                  <div class="md">{tr("disconnected")}</div>
                </div>
              )}
            </div>

            {/* Center Hub: Sparrow */}
            <div class="rt-col" style={{ alignItems: "center" }}>
              <div class="rt-hub">
                <SparrowLogo size={22} />
                <div class="rt-hub-name">sparrow</div>
                <div class="rt-hub-addr">{status?.listen || "127.0.0.1:8787"}</div>
                <span class="pill" style={{ marginTop: "2px" }}>
                  {strategyLabel(activeGroup.strategy, lang)}
                </span>
              </div>
            </div>

            {/* Right Column: Live Candidates */}
            <div class="rt-col">
              {candidateList.slice(0, 6).map((c: any, idx: number) => {
                const prov = providers.find((p: any) => p.id === c.provider);
                const meta = lookupProviderMeta(c.provider, prov?.base_url);
                const rt = accounts.find((a: any) => a.provider === c.provider && a.account === c.account);
                const isCooling = rt?.status === "cooldown";
                const isLastHit = lastEvent && lastEvent.provider === c.provider && lastEvent.upstream_model === c.model;
                const keyCount = prov?.accounts?.length ?? 1;

                return (
                  <div
                    key={`${c.provider}-${c.account}-${c.model}-${idx}`}
                    class={`rt-cand ${idx === 0 ? "first" : ""} ${isCooling ? "cooling" : ""}`}
                  >
                    <span class={`status-dot ${isCooling ? "warn" : idx === 0 ? "ok" : ""}`} />
                    <ProviderBadge id={c.provider} baseUrl={prov?.base_url} size="sm" />
                    <div class="rt-cand-meta">
                      <span class="rt-cand-prov">{meta.name}</span>
                      <span class="rt-cand-model">{c.model}</span>
                    </div>
                    <span class={`faint ${isCooling ? "" : ""}`} style={{ fontSize: "11.5px", color: isCooling ? "var(--red)" : undefined }}>
                      {isCooling
                        ? `${tr("rt_cooling")} (${rt.cooldown_remaining_secs}s)`
                        : isLastHit
                          ? tr("rt_responding")
                          : `${keyCount} ${tr("rt_key_label")}`}
                    </span>
                  </div>
                );
              })}
            </div>
          </div>

          <div class="rt-summary">
            <div style={{ fontSize: "13px", fontWeight: 500 }}>
              {candidateList[0] ? (
                <>
                  {lookupProviderMeta(candidateList[0].provider).name} {tr("rt_first_choice")} ·{" "}
                  <span class="mono muted">{candidateList[0].model}</span>
                </>
              ) : (
                <span class="muted">{tr("rt_no_members")}</span>
              )}
            </div>
            <div class="rt-stats">
              <div class="rt-stat">
                <div class="rt-stat-val">{status?.requests_total ?? 0}</div>
                <div class="rt-stat-lbl">{tr("rt_reqs")}</div>
              </div>
              <div class="rt-stat">
                <div class="rt-stat-val">{failovers}</div>
                <div class="rt-stat-lbl">{tr("rt_failovers")}</div>
              </div>
              <div class="rt-stat">
                <div class="rt-stat-val">{lastLatency != null ? `${lastLatency}ms` : "—"}</div>
                <div class="rt-stat-lbl">{tr("rt_latency")}</div>
              </div>
            </div>
          </div>

          <div class="rt-trace">
            <div class="rt-trace-title">{tr("rt_trace_title")}</div>
            {events.length === 0 ? (
              <div class="muted" style={{ fontSize: "12px" }}>
                {tr("rt_trace_empty")}
              </div>
            ) : (
              <ul class="rt-trace-list">
                {events.slice(0, 4).map((ev: any, i: number) => (
                  <li class={i === 0 ? "strong" : ""} key={i}>
                    <span>
                      <span class="mono">{ev.model}</span> →{" "}
                      <span class="mono">
                        {ev.provider}/{ev.upstream_model}@{ev.account}
                      </span>{" "}
                      ({ev.status} · {ev.ms}ms
                      {ev.failed_before?.length ? ` · 改道自 ${ev.failed_before.join(", ")}` : ""})
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </div>
      )}

      <div class="section-bar">
        <h3>{tr("rt_groups")}</h3>
        <div class="section-bar-right">
          <span>{tr("rt_group_hint")}</span>
          <button
            type="button"
            class="btn sm primary"
            onClick={() => setEditingGroup({ isNew: true, id: "", strategy: "order", members: [] })}
          >
            {tr("rt_new_group")}
          </button>
        </div>
      </div>

      {editingGroup && (
        <GroupBuilderSheet
          initial={editingGroup}
          providers={providers}
          strategies={allStrategies}
          lang={lang}
          onCancel={() => setEditingGroup(null)}
          onSaved={async () => {
            setEditingGroup(null);
            notify(tr("rt_group_saved"));
            await refresh();
          }}
          notify={notify}
        />
      )}

      <div class="list" style={{ marginTop: editingGroup ? "12px" : 0 }}>
        {groups.length === 0 && <div class="empty-box">{tr("rt_no_groups")}</div>}
        {groups.map((g: any) => {
          const memProvs = (g.members ?? []).map((m: any) => {
            const p = providers.find((x: any) => x.id === m.provider);
            return { id: m.provider, base_url: p?.base_url };
          });
          const chain = (g.members ?? [])
            .map((m: any) => `${lookupProviderMeta(m.provider).name} · ${m.model}${m.weight > 1 ? ` ×${m.weight}` : ""}`)
            .join(" → ");
          return (
            <div class="list-item" key={g.id}>
              <div class="row">
                <IconStack providers={memProvs} />
                <div class="who">
                  <div class="who-title">
                    <span>{humanizeGroupId(g.id)}</span>
                    <span class="mono faint">group/{g.id}</span>
                  </div>
                  <div class="who-sub">{chain || tr("rt_no_members")}</div>
                </div>
                <span class="pill">{strategyLabel(g.strategy, lang)}</span>
                <button
                  type="button"
                  class="btn sm ghost"
                  onClick={() => setEditingGroup({ isNew: false, ...g, members: [...(g.members ?? [])] })}
                >
                  {tr("edit")}
                </button>
                <button
                  type="button"
                  class="btn sm ghost"
                  style={{ color: "var(--red)" }}
                  onClick={async () => {
                    try {
                      await api(`/groups/${g.id}`, { method: "DELETE" });
                      notify(tr("rt_group_deleted"));
                      await refresh();
                    } catch (e: any) {
                      notify(String(e?.message ?? e), true);
                    }
                  }}
                >
                  {tr("delete")}
                </button>
              </div>
            </div>
          );
        })}
      </div>
    </>
  );
}

function GroupBuilderSheet({ initial, providers, strategies, lang, onCancel, onSaved, notify }: any) {
  const [id, setId] = useState(initial.id || "");
  const [strategy, setStrategy] = useState(initial.strategy || "order");
  const [members, setMembers] = useState<any[]>(initial.members ?? []);
  const tr = (k: Parameters<typeof t>[1]) => t(lang, k);

  const addMember = (provider: string, model: string) => {
    setMembers([...members, { provider, model, weight: 1 }]);
  };

  const move = (idx: number, delta: number) => {
    const next = [...members];
    const target = idx + delta;
    if (target < 0 || target >= next.length) return;
    const tmp = next[idx];
    next[idx] = next[target];
    next[target] = tmp;
    setMembers(next);
  };

  const submit = async (e: Event) => {
    e.preventDefault();
    if (!id.trim() || members.length === 0) return;
    try {
      const payload = { id: id.trim(), strategy, enabled: true, members };
      if (initial.isNew) {
        await api("/groups", { method: "POST", body: JSON.stringify(payload) });
      } else {
        await api(`/groups/${initial.id}`, { method: "PUT", body: JSON.stringify(payload) });
      }
      await onSaved();
    } catch (err: any) {
      notify(String(err?.message ?? err), true);
    }
  };

  return (
    <div class="sheet-card" style={{ marginTop: 0 }}>
      <div class="sheet-head">
        <h3>{initial.isNew ? tr("rt_new_group") : tr("rt_edit_group")}</h3>
        <button type="button" class="btn ghost sm" onClick={onCancel}>
          {tr("close")}
        </button>
      </div>
      <form onSubmit={submit}>
        <div class="form-grid">
          <div class="field">
            <label>{tr("rt_group_id")}</label>
            <input
              class="input mono"
              required
              disabled={!initial.isNew}
              value={id}
              placeholder="daily-coding"
              onInput={(e) => setId((e.target as HTMLInputElement).value)}
            />
          </div>
          <div class="field">
            <label>{tr("rt_strategy")}</label>
            <select class="select" value={strategy} onChange={(e) => setStrategy((e.target as HTMLSelectElement).value)}>
              {strategies.map((s: string) => (
                <option value={s}>{strategyLabel(s, lang)}</option>
              ))}
            </select>
          </div>
        </div>

        <div class="field" style={{ marginBottom: "12px" }}>
          <label>{tr("rt_members")}</label>
          {members.length === 0 && <div class="faint" style={{ fontSize: "12px" }}>{tr("rt_no_members")}</div>}
          {members.map((m, idx) => (
            <div class="acc-row" key={idx}>
              <ProviderBadge id={m.provider} size="xs" />
              <span class="mono" style={{ flex: 1 }}>
                {m.provider}/{m.model}
              </span>
              <span class="faint" style={{ fontSize: "11px" }}>
                ×{m.weight ?? 1}
              </span>
              <button
                type="button"
                class="btn sm ghost"
                onClick={() =>
                  setMembers(members.map((x, i) => (i === idx ? { ...x, weight: Math.max(1, (x.weight ?? 1) - 1) } : x)))
                }
              >
                -
              </button>
              <button
                type="button"
                class="btn sm ghost"
                onClick={() => setMembers(members.map((x, i) => (i === idx ? { ...x, weight: (x.weight ?? 1) + 1 } : x)))}
              >
                +
              </button>
              <button type="button" class="btn sm ghost" onClick={() => move(idx, -1)}>
                ↑
              </button>
              <button type="button" class="btn sm ghost" onClick={() => move(idx, 1)}>
                ↓
              </button>
              <button type="button" class="btn sm ghost" onClick={() => setMembers(members.filter((_, i) => i !== idx))}>
                ×
              </button>
            </div>
          ))}
        </div>

        <div class="field" style={{ marginBottom: "14px" }}>
          <label>{tr("rt_pick_to_add")}</label>
          <div class="chips">
            {providers.flatMap((p: any) =>
              (p.models ?? []).map((m: string) => (
                <button type="button" class="btn sm" key={`${p.id}/${m}`} onClick={() => addMember(p.id, m)}>
                  <ProviderBadge id={p.id} baseUrl={p.base_url} size="xs" />
                  <span class="mono">
                    {p.id}/{m}
                  </span>
                </button>
              )),
            )}
          </div>
        </div>

        <div class="row-actions" style={{ justifyContent: "flex-end" }}>
          <button type="button" class="btn ghost" onClick={onCancel}>
            {tr("cancel")}
          </button>
          <button type="submit" class="btn primary" disabled={!id.trim() || members.length === 0}>
            {tr("save")}
          </button>
        </div>
      </form>
    </div>
  );
}

/* ============================================================================
 * 4. Gateway View
 * ========================================================================== */

function GatewayView({ status, models, events, lang, notify }: any) {
  const [model, setModel] = useState(models[0] ?? "");
  const [prompt, setPrompt] = useState("Reply with ok.");
  const [testing, setTesting] = useState(false);
  const [result, setResult] = useState<any>(null);
  const tr = (k: Parameters<typeof t>[1]) => t(lang, k);

  useEffect(() => {
    if (!model && models.length) setModel(models[0]);
  }, [models]);

  const base = status?.listen ? `http://${status.listen.replace("0.0.0.0", "127.0.0.1")}` : window.location.origin;
  const endpoints = [
    ["OpenAI Chat", `${base}/v1/chat/completions`],
    ["OpenAI Responses", `${base}/v1/responses`],
    ["Anthropic Messages", `${base}/v1/messages`],
    ["Google Gemini", `${base}/v1beta/models/{model}:generateContent`],
  ];

  const copy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      notify(tr("copied"));
    } catch {
      notify(text);
    }
  };

  const runTest = async (e: Event) => {
    e.preventDefault();
    if (!model) return;
    setTesting(true);
    setResult(null);
    try {
      const res = await api("/test", { method: "POST", body: JSON.stringify({ model, prompt }) });
      setResult(res);
    } catch (err: any) {
      notify(String(err?.message ?? err), true);
    } finally {
      setTesting(false);
    }
  };

  return (
    <>
      <div class="kpi-row">
        <div class="kpi">
          <div class="kpi-label">{tr("gw_status")}</div>
          <div class="kpi-val" style={{ fontSize: "15px", display: "flex", alignItems: "center", gap: "7px", marginTop: "8px" }}>
            <span class="status-dot ok" />
            {tr("gw_running")}
          </div>
        </div>
        <div class="kpi">
          <div class="kpi-label">{tr("gw_listen")}</div>
          <div class="kpi-val mono" style={{ fontSize: "14px", marginTop: "9px" }}>
            {status?.listen || "—"}
          </div>
        </div>
        <div class="kpi">
          <div class="kpi-label">{tr("rt_reqs")}</div>
          <div class="kpi-val">{status?.requests_total ?? 0}</div>
        </div>
        <div class="kpi">
          <div class="kpi-label">{tr("gw_uptime")}</div>
          <div class="kpi-val" style={{ fontSize: "16px", marginTop: "7px" }}>
            {formatDuration(status?.uptime_secs ?? 0)}
          </div>
        </div>
      </div>

      <div class="section-bar" style={{ marginTop: "6px" }}>
        <h3>{tr("gw_endpoints")}</h3>
      </div>
      <div class="list">
        {endpoints.map(([label, url]) => (
          <div class="list-item" key={label}>
            <div class="row" style={{ minHeight: "48px", padding: "10px 16px" }}>
              <span style={{ width: "150px", fontWeight: 500 }}>{label}</span>
              <span class="mono muted" style={{ flex: 1, overflow: "hidden", textOverflow: "ellipsis" }}>
                {url}
              </span>
              <button type="button" class="btn sm ghost" onClick={() => copy(url)}>
                {tr("copy")}
              </button>
            </div>
          </div>
        ))}
      </div>

      <div class="section-bar">
        <h3>{tr("gw_tester")}</h3>
      </div>
      <div class="sheet-card" style={{ marginTop: 0 }}>
        <form class="row-actions" onSubmit={runTest}>
          <select
            class="select mono"
            style={{ width: "240px" }}
            value={model}
            onChange={(e) => setModel((e.target as HTMLSelectElement).value)}
          >
            {models.length === 0 && <option value="">{tr("empty")}</option>}
            {models.map((m: string) => (
              <option value={m}>{m}</option>
            ))}
          </select>
          <input
            class="input"
            style={{ flex: 1, minWidth: "160px" }}
            value={prompt}
            placeholder={tr("gw_prompt_ph")}
            onInput={(e) => setPrompt((e.target as HTMLInputElement).value)}
          />
          <button type="submit" class="btn primary" disabled={testing || !model}>
            {testing ? tr("testing") : tr("test")}
          </button>
        </form>
        {result && (
          <div class="mono" style={{ marginTop: "12px", fontSize: "12px" }}>
            <span class={`pill ${result.ok ? "ok" : "err"}`}>{result.ok ? "OK" : "ERR"}</span> {result.status} ·{" "}
            {result.latency_ms}ms · {result.provider}/{result.upstream_model}@{result.account}
            <div class="muted" style={{ marginTop: "6px" }}>
              {result.preview ?? result.error}
            </div>
          </div>
        )}
      </div>

      <div class="section-bar">
        <h3>{tr("gw_logs")}</h3>
      </div>
      <div class="list" style={{ overflowX: "auto" }}>
        <table class="log-table">
          <thead>
            <tr>
              <th>{tr("gw_model_col")}</th>
              <th>{tr("gw_target_col")}</th>
              <th>{tr("gw_status_col")}</th>
              <th>{tr("gw_latency_col")}</th>
              <th>{tr("gw_failover_col")}</th>
            </tr>
          </thead>
          <tbody>
            {events.length === 0 && (
              <tr>
                <td colSpan={5} class="muted" style={{ textAlign: "center", padding: "22px" }}>
                  {tr("gw_waiting")}
                </td>
              </tr>
            )}
            {events.map((ev: any, i: number) => (
              <tr key={i}>
                <td class="mono">{ev.model}</td>
                <td class="mono">
                  {ev.provider}/{ev.upstream_model}@{ev.account}
                </td>
                <td>
                  <span class={`pill ${ev.status < 400 ? "ok" : "err"}`}>{ev.status}</span>
                </td>
                <td class="mono">{ev.ms}ms</td>
                <td class="muted mono">{ev.failed_before?.length ? ev.failed_before.join(", ") : "—"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}

/* ============================================================================
 * 5. Plugins & Bun Sidecar View
 * ========================================================================== */

function PluginsView({ plugins, strategies, sidecar, lang, refresh, notify, initialShowAdd, onConsumedShowAdd }: any) {
  const [showAdd, setShowAdd] = useState(Boolean(initialShowAdd));
  const [id, setId] = useState("");
  const [path, setPath] = useState("");
  const [kind, setKind] = useState("auto");
  const [discovered, setDiscovered] = useState<any[]>(sidecar?.cached_providers ?? []);
  const [keyDrafts, setKeyDrafts] = useState<Record<string, string>>({});
  const tr = (k: Parameters<typeof t>[1]) => t(lang, k);

  useEffect(() => {
    if (initialShowAdd) {
      setShowAdd(true);
      onConsumedShowAdd?.();
    }
  }, [initialShowAdd]);

  useEffect(() => {
    if (discovered.length === 0 && sidecar?.cached_providers?.length) {
      setDiscovered(sidecar.cached_providers);
    }
  }, [sidecar]);

  const addPlugin = async (e: Event) => {
    e.preventDefault();
    try {
      await api("/plugins", {
        method: "POST",
        body: JSON.stringify({ id: id.trim(), path: path.trim(), kind, enabled: true }),
      });
      setId("");
      setPath("");
      setShowAdd(false);
      notify(tr("pl_added"));
      await refresh();
    } catch (err: any) {
      notify(String(err?.message ?? err), true);
    }
  };

  const togglePlugin = async (p: any) => {
    try {
      const cfg = await api("/config");
      const entry = (cfg.plugins ?? []).find((x: any) => x.id === p.id);
      if (!entry) return;
      await api(`/plugins/${p.id}`, {
        method: "PUT",
        body: JSON.stringify({ ...entry, enabled: !p.enabled }),
      });
      await refresh();
    } catch (err: any) {
      notify(String(err?.message ?? err), true);
    }
  };

  const discover = async (sync: boolean) => {
    try {
      const res = await api("/sidecar/providers", {
        method: "POST",
        body: JSON.stringify({ sync }),
      });
      setDiscovered(res.providers ?? []);
      if (sync) notify(tr("sc_synced"));
      await refresh();
    } catch (err: any) {
      notify(String(err?.message ?? err), true);
    }
  };

  return (
    <>
      <div class="list">
        {plugins.length === 0 && <div class="empty-box">{tr("pl_empty")}</div>}
        {plugins.map((p: any) => (
          <div class="list-item" key={p.id}>
            <div class="row">
              <span class="badge-ic" style={{ background: p.kind === "provider" ? "#0891b2" : "#6366f1" }}>
                {p.kind === "provider" ? "P" : "JS"}
              </span>
              <div class="who">
                <div class="who-title">
                  <span>{p.id}</span>
                  <span class={`pill ${p.kind === "provider" || p.agents?.length ? "accent" : ""}`}>
                    {p.kind === "provider"
                      ? tr("pl_provider")
                      : p.agents?.length
                        ? lang === "zh"
                          ? `Agent 插件 (${p.agents.length})`
                          : `Agent (${p.agents.length})`
                        : tr("pl_middleware")}
                  </span>
                </div>
                <div class="who-sub mono">
                  {p.path}
                  {p.agents?.length ? ` · agents: ${p.agents.join(", ")}` : ""}
                  {` · ${p.calls ?? 0} ${tr("pl_calls")}`}
                  {p.avg_micros ? ` · ${(p.avg_micros / 1000).toFixed(2)}ms` : ""}
                  {p.failures ? ` · ${p.failures} ${tr("pl_fails")}` : ""}
                </div>
              </div>
              <Switch checked={Boolean(p.enabled)} onToggle={() => togglePlugin(p)} />
              <button
                type="button"
                class="btn sm ghost"
                style={{ color: "var(--red)" }}
                onClick={async () => {
                  try {
                    await api(`/plugins/${p.id}`, { method: "DELETE" });
                    notify(tr("pl_deleted"));
                    await refresh();
                  } catch (e: any) {
                    notify(String(e?.message ?? e), true);
                  }
                }}
              >
                {tr("delete")}
              </button>
            </div>
          </div>
        ))}
      </div>

      <div style={{ marginTop: "10px", paddingLeft: "4px" }}>
        <button type="button" class="text-link" onClick={() => setShowAdd((v) => !v)}>
          {tr("pl_add")}
        </button>
      </div>

      {showAdd && (
        <div class="sheet-card">
          <form onSubmit={addPlugin}>
            <div class="form-grid">
              <div class="field">
                <label>{tr("pl_id")}</label>
                <input class="input mono" required value={id} onInput={(e) => setId((e.target as HTMLInputElement).value)} placeholder="redact-headers" />
              </div>
              <div class="field">
                <label>{tr("pl_kind")}</label>
                <select class="select" value={kind} onChange={(e) => setKind((e.target as HTMLSelectElement).value)}>
                  <option value="auto">auto</option>
                  <option value="middleware">{tr("pl_middleware")}</option>
                  <option value="provider">{tr("pl_provider")}</option>
                </select>
              </div>
              <div class="field" style={{ gridColumn: "1 / -1" }}>
                <label>{tr("pl_path")}</label>
                <input
                  class="input mono"
                  required
                  value={path}
                  onInput={(e) => setPath((e.target as HTMLInputElement).value)}
                  placeholder="/path/to/plugin.middleware.js or my-agent.agent.js"
                />
              </div>
            </div>
            <div class="row-actions" style={{ justifyContent: "flex-end" }}>
              <button type="button" class="btn ghost sm" onClick={() => setShowAdd(false)}>
                {tr("cancel")}
              </button>
              <button type="submit" class="btn primary sm">
                {tr("add")}
              </button>
            </div>
          </form>
        </div>
      )}

      <div class="section-bar">
        <h3>{tr("sc_title")}</h3>
        <div class="section-bar-right">
          <span class={`pill ${sidecar?.running ? "ok" : ""}`}>
            {sidecar?.running ? `${tr("sc_running")} (${sidecar.transport})` : tr("sc_idle")}
          </span>
        </div>
      </div>

      <div class="sheet-card" style={{ marginTop: 0 }}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "12px", flexWrap: "wrap" }}>
          <span class="muted" style={{ fontSize: "12.5px" }}>
            {tr("sc_hint")}
          </span>
          <div class="row-actions">
            <button type="button" class="btn sm" onClick={() => discover(false)}>
              {tr("sc_discover")}
            </button>
            <button type="button" class="btn sm primary" onClick={() => discover(true)}>
              {tr("sc_sync")}
            </button>
          </div>
        </div>

        {discovered.length > 0 && (
          <div style={{ marginTop: "14px" }}>
            {discovered.map((sp: any) => (
              <div class="acc-row" key={sp.id}>
                <ProviderBadge id={sp.id} size="xs" />
                <span style={{ fontWeight: 600, minWidth: "120px" }}>{sp.name || sp.id}</span>
                <span class="muted mono" style={{ flex: 1 }}>
                  {(sp.models ?? []).slice(0, 3).join(", ")}
                </span>
                <input
                  class="input mono"
                  style={{ width: "200px" }}
                  type="password"
                  placeholder={tr("sc_key_ph")}
                  value={keyDrafts[sp.id] ?? ""}
                  onInput={(e) => setKeyDrafts({ ...keyDrafts, [sp.id]: (e.target as HTMLInputElement).value })}
                />
                <button
                  type="button"
                  class="btn sm"
                  onClick={async () => {
                    const key = (keyDrafts[sp.id] ?? "").trim();
                    if (!key) return;
                    try {
                      await api("/sidecar/auth/apikey", {
                        method: "POST",
                        body: JSON.stringify({ provider: sp.id, account: "main", key }),
                      });
                      setKeyDrafts({ ...keyDrafts, [sp.id]: "" });
                      notify(tr("sc_sign_in"));
                      refresh();
                    } catch (e: any) {
                      notify(String(e?.message ?? e), true);
                    }
                  }}
                >
                  {tr("sc_sign_in")}
                </button>
              </div>
            ))}
          </div>
        )}
      </div>

      {strategies.length > 0 && (
        <>
          <div class="section-bar">
            <h3>{tr("pl_strategy")}</h3>
          </div>
          <div class="list">
            {strategies.map((s: any) => (
              <div class="list-item" key={s.id}>
                <div class="row" style={{ minHeight: "46px" }}>
                  <span class="pill accent mono">{s.id}</span>
                  <span style={{ flex: 1 }}>{s.name}</span>
                  <span class="muted mono">{s.plugin}</span>
                </div>
              </div>
            ))}
          </div>
        </>
      )}
    </>
  );
}

/* ============================================================================
 * 6. Settings View
 * ========================================================================== */

function SettingsView({ status, theme, lang, onTheme, onLang, onBack, onSignOut, refresh, notify }: any) {
  const tr = (k: Parameters<typeof t>[1]) => t(lang, k);
  return (
    <>
      <div class="catalog-head">
        <button type="button" class="btn ghost sm" onClick={onBack}>
          ← {tr("back")}
        </button>
        <h2>{tr("settings")}</h2>
      </div>

      <div class="list">
        <div class="list-item">
          <div class="row">
            <div class="who">
              <div class="who-title">{tr("set_appearance")}</div>
            </div>
            <div class="mini-seg">
              <button type="button" class={theme === "dark" ? "on" : ""} onClick={() => theme !== "dark" && onTheme()}>
                {tr("set_dark")}
              </button>
              <button type="button" class={theme === "light" ? "on" : ""} onClick={() => theme !== "light" && onTheme()}>
                {tr("set_light")}
              </button>
            </div>
          </div>
        </div>

        <div class="list-item">
          <div class="row">
            <div class="who">
              <div class="who-title">{tr("set_language")}</div>
            </div>
            <div class="mini-seg">
              <button type="button" class={lang === "zh" ? "on" : ""} onClick={() => onLang("zh")}>
                简体中文
              </button>
              <button type="button" class={lang === "en" ? "on" : ""} onClick={() => onLang("en")}>
                English
              </button>
            </div>
          </div>
        </div>

        <div class="list-item">
          <div class="row">
            <div class="who">
              <div class="who-title">{tr("set_config")}</div>
              <div class="who-sub mono">{status?.config_path || "—"}</div>
            </div>
            <button
              type="button"
              class="btn sm"
              onClick={async () => {
                try {
                  await api("/config/reload", { method: "POST" });
                  notify(tr("set_reloaded"));
                  refresh();
                } catch (e: any) {
                  notify(String(e?.message ?? e), true);
                }
              }}
            >
              {tr("set_reload")}
            </button>
          </div>
        </div>

        <div class="list-item">
          <div class="row">
            <div class="who">
              <div class="who-title">{tr("set_session")}</div>
              <div class="who-sub">{tr("set_session_desc")}</div>
            </div>
            <button type="button" class="btn sm danger" onClick={onSignOut}>
              {tr("sign_out")}
            </button>
          </div>
        </div>

        <div class="list-item">
          <div class="row">
            <div class="who">
              <div class="who-title">sparrow</div>
              <div class="who-sub mono">
                {tr("set_version")} {status?.version || "0.1.0"} · {status?.listen || ""}
              </div>
            </div>
          </div>
        </div>
      </div>
    </>
  );
}
