//! Deterministic per-install HMAC-SHA256 `account.ref` generator so middleware
//! can distinguish accounts consistently without ever seeing raw account IDs.

use std::path::Path;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

const KEY_FILE: &str = "account-ref.key";

/// Load the 32-byte key from `<config_dir>/account-ref.key`, creating it on first run.
/// Never overwrites an unreadable existing file; falls back to an ephemeral key instead.
pub fn load_or_create_key(config_dir: Option<&Path>) -> Vec<u8> {
    if let Some(dir) = config_dir {
        let path = dir.join(KEY_FILE);
        match std::fs::read(&path) {
            Ok(bytes) if bytes.len() >= 16 => return bytes,
            Ok(_) => {
                tracing::warn!(path = %path.display(), "account-ref.key is invalid/short; using ephemeral key without overwriting");
                return ephemeral_key();
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let key = ephemeral_key();
                if let Err(we) = sparrow_core::config::write_atomic(&path, &key) {
                    tracing::warn!(path = %path.display(), error = %we, "failed to persist account-ref.key; using ephemeral key");
                }
                return key;
            }
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "failed to read account-ref.key; using ephemeral key without overwriting");
                return ephemeral_key();
            }
        }
    }
    ephemeral_key()
}

fn ephemeral_key() -> Vec<u8> {
    let hex = sparrow_core::config::random_hex(32);
    hex.into_bytes()
}

/// First 16 bytes (32 lowercase hex chars) of HMAC-SHA256 keyed by `key`.
pub fn compute(key: &[u8], plugin_name: &str, provider_id: &str, account_id: &str) -> String {
    let Ok(mut mac) = HmacSha256::new_from_slice(key) else {
        return String::new();
    };
    mac.update(plugin_name.to_ascii_lowercase().as_bytes());
    mac.update(b"\0");
    mac.update(provider_id.to_ascii_lowercase().as_bytes());
    mac.update(b"\0");
    mac.update(account_id.to_ascii_lowercase().as_bytes());
    let digest = mac.finalize().into_bytes();
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_scoped_per_plugin() {
        let key = b"super-secret-install-key-1234567";
        let r1 = compute(key, "plug-a", "openai", "acct-1");
        let r2 = compute(key, "plug-a", "openai", "acct-1");
        let r3 = compute(key, "plug-b", "openai", "acct-1");
        assert_eq!(r1.len(), 32);
        assert_eq!(r1, r2);
        assert_ne!(r1, r3);
        assert!(!r1.contains("acct-1"));
    }
}
