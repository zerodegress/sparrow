//! Preserves unmodified JSON integers outside IEEE-754 float64 safe range
//! (`±9007199254740991`, e.g. Snowflake IDs and 64-bit keys) across JS
//! `JSON.parse` / `JSON.stringify` round-trips.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

const MAX_SAFE_INT: i128 = 9_007_199_254_740_991;

/// Record of an unsafe integer literal at a hashed JSON path.
#[derive(Debug, Clone)]
pub struct UnsafeInt {
    pub raw: String,
    pub as_f64_bits: u64,
}

/// Zero-allocation fast path: returns true only if `bytes` contains a run of
/// at least 16 consecutive ASCII digits (the shortest integer > 2^53 - 1).
pub fn has_long_digits(bytes: &[u8]) -> bool {
    let mut run = 0usize;
    for &b in bytes {
        if b.is_ascii_digit() {
            run += 1;
            if run >= 16 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

#[derive(Clone, Hash)]
enum PathSeg {
    Key(String),
    Index(usize),
}

fn path_hash(path: &[PathSeg]) -> u64 {
    let mut h = DefaultHasher::new();
    path.hash(&mut h);
    h.finish()
}

/// Scan `data` for JSON integer literals whose value exceeds ±(2^53 - 1).
pub fn scan_unsafe_ints(data: &[u8]) -> HashMap<u64, UnsafeInt> {
    let mut out = HashMap::new();
    if !has_long_digits(data) {
        return out;
    }
    let mut scanner = Scanner { b: data, i: 0 };
    let mut path = Vec::new();
    scanner.scan_value(&mut path, &mut out);
    out
}

/// Restore unmodified unsafe integer literals in `out` when their JS f64 value
/// still matches the rounded original value from `saved`.
pub fn restore_unsafe_ints(out: &[u8], saved: &HashMap<u64, UnsafeInt>) -> Vec<u8> {
    if saved.is_empty() {
        return out.to_vec();
    }
    let mut scanner = Scanner { b: out, i: 0 };
    let mut path = Vec::new();
    let mut edits: Vec<(usize, usize, &str)> = Vec::new();
    scanner.collect_edits(&mut path, saved, &mut edits);
    if edits.is_empty() {
        return out.to_vec();
    }
    let mut result = Vec::with_capacity(out.len() + 32);
    let mut cursor = 0usize;
    for (start, end, raw) in edits {
        result.extend_from_slice(&out[cursor..start]);
        result.extend_from_slice(raw.as_bytes());
        cursor = end;
    }
    result.extend_from_slice(&out[cursor..]);
    result
}

struct Scanner<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Scanner<'a> {
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
    }

    fn read_string(&mut self) -> Option<String> {
        if self.i >= self.b.len() || self.b[self.i] != b'"' {
            return None;
        }
        let start = self.i;
        self.i += 1;
        while self.i < self.b.len() {
            match self.b[self.i] {
                b'\\' => self.i += 2,
                b'"' => {
                    self.i += 1;
                    let s = std::str::from_utf8(&self.b[start..self.i]).ok()?;
                    return serde_json::from_str::<String>(s).ok();
                }
                _ => self.i += 1,
            }
        }
        None
    }

    fn read_number_span(&mut self) -> (usize, usize, bool) {
        let start = self.i;
        if self.i < self.b.len() && self.b[self.i] == b'-' {
            self.i += 1;
        }
        let mut is_int = true;
        while self.i < self.b.len() {
            match self.b[self.i] {
                b'0'..=b'9' => self.i += 1,
                b'.' | b'e' | b'E' | b'+' | b'-' => {
                    is_int = false;
                    self.i += 1;
                }
                _ => break,
            }
        }
        (start, self.i, is_int)
    }

    fn scan_value(&mut self, path: &mut Vec<PathSeg>, out: &mut HashMap<u64, UnsafeInt>) {
        self.skip_ws();
        if self.i >= self.b.len() {
            return;
        }
        match self.b[self.i] {
            b'"' => {
                let _ = self.read_string();
            }
            b'{' => {
                self.i += 1;
                loop {
                    self.skip_ws();
                    if self.i >= self.b.len() || self.b[self.i] == b'}' {
                        self.i = (self.i + 1).min(self.b.len());
                        break;
                    }
                    let Some(key) = self.read_string() else { break };
                    self.skip_ws();
                    if self.i < self.b.len() && self.b[self.i] == b':' {
                        self.i += 1;
                    }
                    path.push(PathSeg::Key(key));
                    self.scan_value(path, out);
                    path.pop();
                    self.skip_ws();
                    if self.i < self.b.len() && self.b[self.i] == b',' {
                        self.i += 1;
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut idx = 0usize;
                loop {
                    self.skip_ws();
                    if self.i >= self.b.len() || self.b[self.i] == b']' {
                        self.i = (self.i + 1).min(self.b.len());
                        break;
                    }
                    path.push(PathSeg::Index(idx));
                    self.scan_value(path, out);
                    path.pop();
                    idx += 1;
                    self.skip_ws();
                    if self.i < self.b.len() && self.b[self.i] == b',' {
                        self.i += 1;
                    }
                }
            }
            b'-' | b'0'..=b'9' => {
                let (s, e, is_int) = self.read_number_span();
                if is_int
                    && let Ok(raw) = std::str::from_utf8(&self.b[s..e])
                    && let Ok(val) = raw.parse::<i128>()
                    && val.abs() > MAX_SAFE_INT
                    && let Ok(f) = raw.parse::<f64>()
                {
                    out.insert(path_hash(path), UnsafeInt { raw: raw.to_string(), as_f64_bits: f.to_bits() });
                }
            }
            _ => {
                while self.i < self.b.len() && !matches!(self.b[self.i], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n') {
                    self.i += 1;
                }
            }
        }
    }

    fn collect_edits<'s>(
        &mut self,
        path: &mut Vec<PathSeg>,
        saved: &'s HashMap<u64, UnsafeInt>,
        edits: &mut Vec<(usize, usize, &'s str)>,
    ) {
        self.skip_ws();
        if self.i >= self.b.len() {
            return;
        }
        match self.b[self.i] {
            b'"' => {
                let _ = self.read_string();
            }
            b'{' => {
                self.i += 1;
                loop {
                    self.skip_ws();
                    if self.i >= self.b.len() || self.b[self.i] == b'}' {
                        self.i = (self.i + 1).min(self.b.len());
                        break;
                    }
                    let Some(key) = self.read_string() else { break };
                    self.skip_ws();
                    if self.i < self.b.len() && self.b[self.i] == b':' {
                        self.i += 1;
                    }
                    path.push(PathSeg::Key(key));
                    self.collect_edits(path, saved, edits);
                    path.pop();
                    self.skip_ws();
                    if self.i < self.b.len() && self.b[self.i] == b',' {
                        self.i += 1;
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut idx = 0usize;
                loop {
                    self.skip_ws();
                    if self.i >= self.b.len() || self.b[self.i] == b']' {
                        self.i = (self.i + 1).min(self.b.len());
                        break;
                    }
                    path.push(PathSeg::Index(idx));
                    self.collect_edits(path, saved, edits);
                    path.pop();
                    idx += 1;
                    self.skip_ws();
                    if self.i < self.b.len() && self.b[self.i] == b',' {
                        self.i += 1;
                    }
                }
            }
            b'-' | b'0'..=b'9' => {
                let (s, e, is_int) = self.read_number_span();
                if is_int
                    && let Some(orig) = saved.get(&path_hash(path))
                    && let Ok(raw) = std::str::from_utf8(&self.b[s..e])
                    && let Ok(f) = raw.parse::<f64>()
                    && f.to_bits() == orig.as_f64_bits
                    && raw != orig.raw
                {
                    edits.push((s, e, orig.raw.as_str()));
                }
            }
            _ => {
                while self.i < self.b.len() && !matches!(self.b[self.i], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n') {
                    self.i += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_unmodified_and_respects_edits() {
        let orig = br#"{"id":9007199254740993,"edited":9007199254740993,"small":42}"#;
        let saved = scan_unsafe_ints(orig);
        assert_eq!(saved.len(), 2);
        let after_js = br#"{"id":9007199254740992,"edited":12345,"small":42}"#;
        let restored = restore_unsafe_ints(after_js, &saved);
        assert_eq!(std::str::from_utf8(&restored).expect("utf8"), r#"{"id":9007199254740993,"edited":12345,"small":42}"#);
    }

    #[test]
    fn fast_path_skips_safe_payloads() {
        assert!(!has_long_digits(br#"{"n":900719925474099}"#));
        assert!(has_long_digits(br#"{"n":9007199254740993}"#));
    }
}
