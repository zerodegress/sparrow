const TOKEN_KEY = "sparrow_admin_token";

export function getToken(): string {
  return localStorage.getItem(TOKEN_KEY) ?? "";
}

export function setToken(token: string): void {
  if (token) localStorage.setItem(TOKEN_KEY, token.trim());
  else localStorage.removeItem(TOKEN_KEY);
}

export async function api<T = any>(path: string, init: RequestInit = {}): Promise<T> {
  const headers = new Headers(init.headers);
  const tok = getToken();
  if (tok) headers.set("Authorization", `Bearer ${tok}`);
  if (init.body && !headers.has("Content-Type")) {
    headers.set("Content-Type", "application/json");
  }
  const res = await fetch(`/api/v1${path}`, { ...init, headers });
  if (res.status === 401) {
    throw new Error("UNAUTHORIZED");
  }
  const text = await res.text();
  const data = text ? JSON.parse(text) : null;
  if (!res.ok) {
    throw new Error(data?.error ?? `HTTP ${res.status}`);
  }
  return data as T;
}

export function subscribeEvents(onEvent: (ev: any) => void, onError?: (err: Error) => void): () => void {
  const ctl = new AbortController();
  const tok = getToken();
  (async () => {
    try {
      const res = await fetch("/api/v1/events", {
        headers: tok ? { Authorization: `Bearer ${tok}` } : {},
        signal: ctl.signal,
      });
      if (!res.ok || !res.body) throw new Error(`HTTP ${res.status}`);
      const reader = res.body.getReader();
      const dec = new TextDecoder();
      let buf = "";
      while (true) {
        const { value, done } = await reader.read();
        if (done) break;
        buf += dec.decode(value, { stream: true });
        let idx;
        while ((idx = buf.indexOf("\n\n")) >= 0) {
          const frame = buf.slice(0, idx);
          buf = buf.slice(idx + 2);
          for (const line of frame.split("\n")) {
            if (line.startsWith("data:")) {
              try {
                onEvent(JSON.parse(line.slice(5).trim()));
              } catch {}
            }
          }
        }
      }
    } catch (e: any) {
      if (!ctl.signal.aborted && onError) onError(e);
    }
  })();
  return () => ctl.abort();
}
