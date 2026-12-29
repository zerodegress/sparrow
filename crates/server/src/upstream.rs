//! Upstream request construction and failure classification.

use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use sparrow_core::Candidate;
use sparrow_protocol::Protocol;

pub fn url_for(c: &Candidate, stream: bool) -> String {
    let base = c.provider.base_url.trim_end_matches('/');
    match c.provider.protocol {
        Protocol::OpenaiChat => format!("{base}/chat/completions"),
        Protocol::OpenaiResponses => format!("{base}/responses"),
        Protocol::Anthropic => format!("{base}/messages"),
        Protocol::Gemini => {
            if stream {
                format!("{base}/models/{}:streamGenerateContent?alt=sse", c.model)
            } else {
                format!("{base}/models/{}:generateContent", c.model)
            }
        }
    }
}

/// Client headers that are forwarded upstream when protocols match.
const PASSTHROUGH: &[&str] = &["anthropic-version", "anthropic-beta", "openai-beta"];

pub fn headers_for(c: &Candidate, inbound: Protocol, client: &axum::http::HeaderMap) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(reqwest::header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    let key = c.account.api_key.as_str();
    let set = |h: &mut HeaderMap, name: &'static str, val: &str| {
        if let Ok(v) = HeaderValue::from_str(val) {
            h.insert(name, v);
        }
    };
    match c.provider.protocol {
        Protocol::OpenaiChat | Protocol::OpenaiResponses => {
            if !key.is_empty() {
                set(&mut h, "authorization", &format!("Bearer {key}"));
            }
        }
        Protocol::Anthropic => {
            if !key.is_empty() {
                set(&mut h, "x-api-key", key);
            }
            set(&mut h, "anthropic-version", "2023-06-01");
        }
        Protocol::Gemini => {
            if !key.is_empty() {
                set(&mut h, "x-goog-api-key", key);
            }
        }
    }
    if inbound == c.provider.protocol {
        for name in PASSTHROUGH {
            if let Some(v) = client.get(*name)
                && let Ok(v) = HeaderValue::from_bytes(v.as_bytes()) {
                    h.insert(*name, v);
                }
        }
    }
    for (k, v) in &c.provider.headers {
        if let (Ok(k), Ok(v)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) {
            h.insert(k, v);
        }
    }
    h
}

/// Whether a non-success upstream reply should fail over to the next candidate.
pub fn should_failover(status: u16, body: &str) -> bool {
    if matches!(status, 401 | 402 | 403 | 408 | 429) || status >= 500 {
        return true;
    }
    let b = body.to_ascii_lowercase();
    b.contains("insufficient_quota") || b.contains("resource_exhausted") || b.contains("quota exceeded") || b.contains("rate limit")
}

pub fn retry_after(h: &reqwest::header::HeaderMap) -> Option<Duration> {
    let v = h.get("retry-after")?.to_str().ok()?;
    v.trim().parse::<u64>().ok().map(|s| Duration::from_secs(s.min(3600)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification() {
        assert!(should_failover(429, ""));
        assert!(should_failover(503, ""));
        assert!(should_failover(400, "{\"error\":{\"code\":\"insufficient_quota\"}}"));
        assert!(!should_failover(400, "bad request"));
        assert!(!should_failover(404, ""));
    }
}
