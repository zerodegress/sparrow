//! Model resolution, routing-group strategies and candidate planning.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::CoreError;
use crate::config::{AccountConfig, Config, ProviderConfig, Strategy};
use crate::pool::{AccountKey, Pool};

/// One concrete attempt: provider + account + upstream model name.
#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub provider: ProviderConfig,
    pub account: AccountConfig,
    pub model: String,
}

impl Candidate {
    pub fn key(&self) -> AccountKey {
        AccountKey::new(&self.provider.id, &self.account.id)
    }
}

/// Seat representation passed to custom JS routing strategies (`*.gateway.js`),
/// matching Magpie's `routes.Seat` camelCase JSON schema.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Seat {
    pub key: String,
    pub account: bool,
    pub known: bool,
    pub learns: bool,
    pub used: f64,
    pub soon: Vec<i64>,
    pub pace: f64,
    pub weight: f64,
    pub resting: bool,
    pub tokens: f64,
}

/// Hook point for custom routing strategies (e.g. `rquickjs` plugins).
pub trait StrategyResolver: Send + Sync {
    /// Returns a permutation of `0..seats.len()`, or `None` to fall back to listed order.
    fn order(&self, strategy_id: &str, pool: &str, seats: &[Seat]) -> Option<Vec<usize>>;
}

fn is_valid_permutation(order: &[usize], len: usize) -> bool {
    if order.len() != len {
        return false;
    }
    let mut seen = vec![false; len];
    for &idx in order {
        if idx >= len || seen[idx] {
            return false;
        }
        seen[idx] = true;
    }
    true
}

/// Tiny xorshift PRNG (no external dependency; quality is fine for load spreading).
pub struct Rng(u64);

impl Rng {
    pub fn seeded() -> Self {
        static SALT: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
        Rng((t ^ SALT.fetch_add(0x9E37_79B9, Ordering::Relaxed)) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

#[derive(Default)]
pub struct Router {
    rotate: Mutex<HashMap<String, usize>>,
}

/// Item being ordered by a strategy.
struct Item<T> {
    value: T,
    seat_key: String,
    weight: u32,
    usage: (u32, u64),
    resting: bool,
}

impl Router {
    pub fn new() -> Self {
        Self::default()
    }

    fn next_rotation(&self, key: &str) -> usize {
        let mut m = match self.rotate.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let c = m.entry(key.to_string()).or_insert(0);
        let v = *c;
        *c = c.wrapping_add(1);
        v
    }

    fn order<T>(
        &self,
        strategy: &Strategy,
        key: &str,
        mut items: Vec<Item<T>>,
        resolver: Option<&dyn StrategyResolver>,
    ) -> Vec<T> {
        match strategy {
            Strategy::Order => {}
            Strategy::Rotate => {
                if !items.is_empty() {
                    let n = self.next_rotation(key) % items.len();
                    items.rotate_left(n);
                }
            }
            Strategy::Weight => {
                // weighted random permutation (sequential weighted draw)
                let mut rng = Rng::seeded();
                let mut out = Vec::with_capacity(items.len());
                while !items.is_empty() {
                    let total: u64 = items.iter().map(|i| i.weight.max(1) as u64).sum();
                    let mut pick = rng.next_u64() % total;
                    let mut idx = 0;
                    for (i, it) in items.iter().enumerate() {
                        let w = it.weight.max(1) as u64;
                        if pick < w {
                            idx = i;
                            break;
                        }
                        pick -= w;
                    }
                    out.push(items.remove(idx));
                }
                items = out;
            }
            Strategy::Usage => items.sort_by_key(|i| i.usage),
            Strategy::Custom(id) => {
                if let Some(res) = resolver {
                    let seats: Vec<Seat> = items
                        .iter()
                        .map(|it| Seat {
                            key: it.seat_key.clone(),
                            account: false,
                            known: false,
                            learns: false,
                            used: it.usage.1 as f64,
                            soon: Vec::new(),
                            pace: 0.0,
                            weight: it.weight.max(1) as f64,
                            resting: it.resting,
                            tokens: it.usage.0 as f64,
                        })
                        .collect();
                    if let Some(perm) = res.order(id, key, &seats)
                        && is_valid_permutation(&perm, items.len())
                    {
                        let mut slots: Vec<Option<Item<T>>> = items.into_iter().map(Some).collect();
                        return perm.into_iter().filter_map(|i| slots[i].take().map(|it| it.value)).collect();
                    }
                }
            }
        }
        items.into_iter().map(|i| i.value).collect()
    }

    /// Accounts of a provider ordered by its account strategy (enabled only).
    fn accounts(&self, p: &ProviderConfig, pool: &Pool, resolver: Option<&dyn StrategyResolver>) -> Vec<AccountConfig> {
        let now = Instant::now();
        let items = p
            .accounts
            .iter()
            .filter(|a| a.enabled)
            .map(|a| {
                let s = pool.snapshot(&AccountKey::new(&p.id, &a.id));
                Item {
                    value: a.clone(),
                    seat_key: format!("{}:{}", p.id, a.id),
                    weight: a.weight,
                    usage: (s.in_flight, s.requests),
                    resting: s.cooling(now),
                }
            })
            .collect();
        self.order(&p.account_strategy, &format!("p:{}", p.id), items, resolver)
    }

    /// Resolve a client-facing model name into an ordered candidate list.
    pub fn plan(&self, cfg: &Config, pool: &Pool, model: &str) -> Result<Vec<Candidate>, CoreError> {
        self.plan_with(cfg, pool, model, None)
    }

    /// Resolve a client-facing model name using an optional custom strategy resolver.
    pub fn plan_with(
        &self,
        cfg: &Config,
        pool: &Pool,
        model: &str,
        resolver: Option<&dyn StrategyResolver>,
    ) -> Result<Vec<Candidate>, CoreError> {
        let mut members: Vec<(ProviderConfig, String)> = Vec::new();
        let now = Instant::now();
        if let Some(gid) = model.strip_prefix("group/") {
            let g = cfg.group(gid).filter(|g| g.enabled).ok_or_else(|| CoreError::UnknownModel(model.into()))?;
            let items = g
                .members
                .iter()
                .filter_map(|m| {
                    let p = cfg.provider(&m.provider).filter(|p| p.enabled)?;
                    let (inf, req, any_ready) = p.accounts.iter().filter(|a| a.enabled).fold((0u32, 0u64, false), |acc, a| {
                        let s = pool.snapshot(&AccountKey::new(&p.id, &a.id));
                        (acc.0 + s.in_flight, acc.1 + s.requests, acc.2 || !s.cooling(now))
                    });
                    Some(Item {
                        value: (p.clone(), m.model.clone()),
                        seat_key: format!("{}/{}", m.provider, m.model),
                        weight: m.weight,
                        usage: (inf, req),
                        resting: !any_ready,
                    })
                })
                .collect();
            members = self.order(&g.strategy, &format!("g:{}", g.id), items, resolver);
        } else if let Some((pid, m)) = model.split_once('/').filter(|(pid, _)| cfg.provider(pid).is_some()) {
            if let Some(p) = cfg.provider(pid).filter(|p| p.enabled) {
                members.push((p.clone(), m.to_string()));
            }
        } else {
            for p in cfg.providers.iter().filter(|p| p.enabled && p.models.iter().any(|x| x == model)) {
                members.push((p.clone(), model.to_string()));
            }
        }
        if members.is_empty() {
            return Err(CoreError::UnknownModel(model.into()));
        }
        let mut ready = Vec::new();
        let mut cooling = Vec::new();
        for (p, m) in members {
            for a in self.accounts(&p, pool, resolver) {
                let st = pool.snapshot(&AccountKey::new(&p.id, &a.id));
                let c = Candidate { provider: p.clone(), account: a, model: m.clone() };
                if st.cooling(now) {
                    cooling.push((st.cooldown_until, c));
                } else {
                    ready.push(c);
                }
            }
        }
        // Accounts in cooldown are last-resort, soonest-expiring first.
        cooling.sort_by_key(|(t, _)| *t);
        ready.extend(cooling.into_iter().map(|(_, c)| c));
        if ready.is_empty() {
            return Err(CoreError::NoCandidates(model.into()));
        }
        Ok(ready)
    }

    /// All client-facing model names.
    pub fn models(cfg: &Config) -> Vec<String> {
        let mut out: Vec<String> = cfg.groups.iter().filter(|g| g.enabled).map(|g| format!("group/{}", g.id)).collect();
        for p in cfg.providers.iter().filter(|p| p.enabled) {
            for m in &p.models {
                out.push(format!("{}/{}", p.id, m));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn cfg() -> Config {
        Config::parse(
            r#"
[[providers]]
id = "a"
protocol = "openai_chat"
base_url = "http://a"
models = ["m1"]
account_strategy = "rotate"
  [[providers.accounts]]
  id = "k1"
  [[providers.accounts]]
  id = "k2"
[[providers]]
id = "b"
protocol = "anthropic"
base_url = "http://b"
models = ["m1", "m2"]
  [[providers.accounts]]
  id = "k1"
[[groups]]
id = "g"
strategy = "order"
  [[groups.members]]
  provider = "b"
  model = "m2"
  [[groups.members]]
  provider = "a"
  model = "m1"
[[groups]]
id = "w"
strategy = "weight"
  [[groups.members]]
  provider = "a"
  model = "m1"
  weight = 1000000
  [[groups.members]]
  provider = "b"
  model = "m2"
  weight = 1
"#,
        )
        .expect("cfg")
    }

    fn names(c: &[Candidate]) -> Vec<String> {
        c.iter().map(|c| format!("{}:{}:{}", c.provider.id, c.account.id, c.model)).collect()
    }

    #[test]
    fn group_order_and_account_rotation() {
        let (cfg, pool, r) = (cfg(), Pool::new(), Router::new());
        let first = names(&r.plan(&cfg, &pool, "group/g").expect("plan"));
        let second = names(&r.plan(&cfg, &pool, "group/g").expect("plan"));
        insta::assert_json_snapshot!((first, second));
    }

    #[test]
    fn bare_and_direct_models() {
        let (cfg, pool, r) = (cfg(), Pool::new(), Router::new());
        assert_eq!(names(&r.plan(&cfg, &pool, "b/m2").expect("plan")), vec!["b:k1:m2"]);
        assert_eq!(r.plan(&cfg, &pool, "m1").expect("plan").len(), 3);
        assert!(r.plan(&cfg, &pool, "nope").is_err());
        assert!(r.plan(&cfg, &pool, "group/missing").is_err());
    }

    #[test]
    fn cooling_accounts_go_last() {
        let (cfg, pool, r) = (cfg(), Pool::new(), Router::new());
        pool.failure(&AccountKey::new("b", "k1"), Duration::from_secs(60), None, "429");
        let plan = names(&r.plan(&cfg, &pool, "group/g").expect("plan"));
        assert_eq!(plan.last().map(String::as_str), Some("b:k1:m2"));
    }

    #[test]
    fn weight_prefers_heavy_member() {
        let (cfg, pool, r) = (cfg(), Pool::new(), Router::new());
        let heavy = (0..50).filter(|_| r.plan(&cfg, &pool, "group/w").expect("plan")[0].provider.id == "a").count();
        assert!(heavy >= 49);
    }

    #[test]
    fn custom_strategy_resolver_and_fail_open() {
        struct Rev;
        impl StrategyResolver for Rev {
            fn order(&self, id: &str, _pool: &str, seats: &[Seat]) -> Option<Vec<usize>> {
                match id {
                    "p/reverse" => Some((0..seats.len()).rev().collect()),
                    "p/invalid" => Some(vec![0, 0]),
                    _ => None,
                }
            }
        }
        let mut c = cfg();
        c.groups[0].strategy = Strategy::Custom("p/reverse".into());
        let (pool, r) = (Pool::new(), Router::new());
        let rev = names(&r.plan_with(&c, &pool, "group/g", Some(&Rev)).expect("plan"));
        assert_eq!(rev[0].split(':').next(), Some("a"));
        assert_eq!(rev.last().map(|s| s.as_str()), Some("b:k1:m2"));

        c.groups[0].strategy = Strategy::Custom("p/invalid".into());
        let fallback = names(&r.plan_with(&c, &pool, "group/g", Some(&Rev)).expect("plan"));
        assert_eq!(fallback[0], "b:k1:m2");
    }
}
