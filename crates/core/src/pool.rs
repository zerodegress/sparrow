//! Account runtime state (cooldown state machine, counters).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AccountKey {
    pub provider: String,
    pub account: String,
}

impl AccountKey {
    pub fn new(provider: &str, account: &str) -> Self {
        AccountKey { provider: provider.into(), account: account.into() }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AccountState {
    pub cooldown_until: Option<Instant>,
    pub consecutive_failures: u32,
    pub requests: u64,
    pub failures: u64,
    pub in_flight: u32,
    pub last_error: Option<String>,
}

impl AccountState {
    pub fn cooling(&self, now: Instant) -> bool {
        self.cooldown_until.is_some_and(|t| t > now)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AccountStatus {
    pub provider: String,
    pub account: String,
    pub status: &'static str,
    pub cooldown_remaining_secs: u64,
    pub consecutive_failures: u32,
    pub requests: u64,
    pub failures: u64,
    pub in_flight: u32,
    pub last_error: Option<String>,
}

type States = Arc<Mutex<HashMap<AccountKey, AccountState>>>;

#[derive(Debug, Default)]
pub struct Pool {
    states: States,
}

fn with_states<R>(states: &States, f: impl FnOnce(&mut HashMap<AccountKey, AccountState>) -> R) -> R {
    let mut g = match states.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    f(&mut g)
}

impl Pool {
    pub fn new() -> Self {
        Self::default()
    }

    fn with<R>(&self, f: impl FnOnce(&mut HashMap<AccountKey, AccountState>) -> R) -> R {
        with_states(&self.states, f)
    }

    pub fn snapshot(&self, key: &AccountKey) -> AccountState {
        self.with(|m| m.get(key).cloned().unwrap_or_default())
    }

    /// Marks the start of a request; the guard decrements `in_flight` on drop.
    pub fn begin(&self, key: &AccountKey) -> InFlight {
        self.with(|m| {
            let s = m.entry(key.clone()).or_default();
            s.in_flight += 1;
            s.requests += 1;
        });
        InFlight { states: self.states.clone(), key: key.clone() }
    }

    pub fn success(&self, key: &AccountKey) {
        self.with(|m| {
            let s = m.entry(key.clone()).or_default();
            s.consecutive_failures = 0;
            s.cooldown_until = None;
        });
    }

    /// Record a failure; puts the account into cooldown. Repeated failures back off
    /// exponentially (capped at 16x) unless an explicit `retry_after` is given.
    pub fn failure(&self, key: &AccountKey, base: Duration, retry_after: Option<Duration>, err: &str) {
        self.with(|m| {
            let s = m.entry(key.clone()).or_default();
            s.consecutive_failures = s.consecutive_failures.saturating_add(1);
            s.failures += 1;
            s.last_error = Some(err.chars().take(300).collect());
            let factor = 1u32 << s.consecutive_failures.saturating_sub(1).min(4);
            let d = retry_after.unwrap_or(base * factor);
            s.cooldown_until = Some(Instant::now() + d);
        });
    }

    pub fn reset(&self, key: &AccountKey) {
        self.with(|m| {
            if let Some(s) = m.get_mut(key) {
                s.cooldown_until = None;
                s.consecutive_failures = 0;
                s.last_error = None;
            }
        });
    }

    pub fn status(&self, provider: &str, account: &str, enabled: bool) -> AccountStatus {
        let s = self.snapshot(&AccountKey::new(provider, account));
        let now = Instant::now();
        let remaining = s.cooldown_until.filter(|t| *t > now).map(|t| (t - now).as_secs() + 1).unwrap_or(0);
        AccountStatus {
            provider: provider.into(),
            account: account.into(),
            status: if !enabled {
                "disabled"
            } else if remaining > 0 {
                "cooldown"
            } else {
                "ready"
            },
            cooldown_remaining_secs: remaining,
            consecutive_failures: s.consecutive_failures,
            requests: s.requests,
            failures: s.failures,
            in_flight: s.in_flight,
            last_error: s.last_error,
        }
    }
}

/// RAII guard counting an in-flight request; `'static` so it can move into stream tasks.
pub struct InFlight {
    states: States,
    key: AccountKey,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        with_states(&self.states, |m| {
            if let Some(s) = m.get_mut(&self.key) {
                s.in_flight = s.in_flight.saturating_sub(1);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cooldown_lifecycle() {
        let p = Pool::new();
        let k = AccountKey::new("p", "a");
        {
            let _g = p.begin(&k);
            assert_eq!(p.snapshot(&k).in_flight, 1);
        }
        assert_eq!(p.snapshot(&k).in_flight, 0);
        p.failure(&k, Duration::from_secs(10), None, "429");
        assert!(p.snapshot(&k).cooling(Instant::now()));
        assert_eq!(p.status("p", "a", true).status, "cooldown");
        p.success(&k);
        assert!(!p.snapshot(&k).cooling(Instant::now()));
        p.failure(&k, Duration::from_secs(10), None, "x");
        p.reset(&k);
        assert_eq!(p.status("p", "a", true).status, "ready");
    }
}
