//! Format-preserving JSON/JSONC surgical editor.
//!
//! Handles `//` and `/* */` comments, trailing commas, UTF-8 BOM, CRLF/LF line
//! endings, and escaped strings (so URLs like `"http://127.0.0.1:8787"` are
//! never mistaken for comments).

use serde_json::Value;

use crate::WiringError;

#[derive(Debug, Clone)]
struct ObjEntry {
    key: String,
    key_start: usize,
    val_start: usize,
    val_end: usize,
    /// Byte offset of the comma immediately following `val_end`, if any.
    trailing_comma: Option<usize>,
}

#[derive(Debug, Clone)]
struct ObjSpan {
    open_brace: usize,
    close_brace: usize,
    entries: Vec<ObjEntry>,
}

fn line_ending(src: &str) -> &'static str {
    if src.contains("\r\n") { "\r\n" } else { "\n" }
}

fn detect_indent(src: &str) -> String {
    for line in src.lines() {
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with("/*") {
            continue;
        }
        let prefix_len = line.len() - trimmed.len();
        if prefix_len > 0 {
            return line[..prefix_len].to_string();
        }
    }
    "  ".into()
}

fn skip_ws_and_comments(bytes: &[u8], mut i: usize) -> Result<usize, WiringError> {
    let n = bytes.len();
    while i < n {
        match bytes[i] {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'/' if i + 1 < n && bytes[i + 1] == b'/' => {
                i += 2;
                while i < n && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < n && bytes[i + 1] == b'*' => {
                i += 2;
                let mut closed = false;
                while i + 1 < n {
                    if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        i += 2;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return Err(WiringError::Parse("unterminated block comment in JSONC".into()));
                }
            }
            _ => break,
        }
    }
    Ok(i)
}

fn skip_string(bytes: &[u8], start: usize) -> Result<usize, WiringError> {
    let n = bytes.len();
    if start >= n || bytes[start] != b'"' {
        return Err(WiringError::Parse(format!("expected '\"' at byte {start}")));
    }
    let mut i = start + 1;
    while i < n {
        match bytes[i] {
            b'\\' => {
                if i + 1 >= n {
                    return Err(WiringError::Parse("unterminated escape in JSON string".into()));
                }
                i += 2;
            }
            b'"' => return Ok(i + 1),
            _ => i += 1,
        }
    }
    Err(WiringError::Parse("unterminated JSON string".into()))
}

fn skip_value(bytes: &[u8], start: usize) -> Result<usize, WiringError> {
    let i = skip_ws_and_comments(bytes, start)?;
    let n = bytes.len();
    if i >= n {
        return Err(WiringError::Parse("unexpected EOF waiting for JSON value".into()));
    }
    match bytes[i] {
        b'"' => skip_string(bytes, i),
        b'{' => {
            let obj = parse_object(bytes, i)?;
            Ok(obj.close_brace + 1)
        }
        b'[' => skip_array(bytes, i),
        _ => {
            // number, true, false, null
            let mut j = i;
            while j < n {
                match bytes[j] {
                    b' ' | b'\t' | b'\r' | b'\n' | b',' | b'}' | b']' | b'/' => break,
                    _ => j += 1,
                }
            }
            if j == i {
                return Err(WiringError::Parse(format!("unexpected byte {:?} at {i}", bytes[i] as char)));
            }
            Ok(j)
        }
    }
}

fn skip_array(bytes: &[u8], start: usize) -> Result<usize, WiringError> {
    let mut i = start + 1;
    loop {
        i = skip_ws_and_comments(bytes, i)?;
        if i >= bytes.len() {
            return Err(WiringError::Parse("unterminated JSON array".into()));
        }
        if bytes[i] == b']' {
            return Ok(i + 1);
        }
        i = skip_value(bytes, i)?;
        i = skip_ws_and_comments(bytes, i)?;
        if i >= bytes.len() {
            return Err(WiringError::Parse("unterminated JSON array".into()));
        }
        if bytes[i] == b',' {
            i += 1;
            continue;
        }
        if bytes[i] == b']' {
            return Ok(i + 1);
        }
        return Err(WiringError::Parse(format!("expected ',' or ']' in array at byte {i}")));
    }
}

fn parse_object(bytes: &[u8], start: usize) -> Result<ObjSpan, WiringError> {
    if start >= bytes.len() || bytes[start] != b'{' {
        return Err(WiringError::Parse(format!("expected '{{' at byte {start}")));
    }
    let mut i = start + 1;
    let mut entries = Vec::new();
    loop {
        i = skip_ws_and_comments(bytes, i)?;
        if i >= bytes.len() {
            return Err(WiringError::Parse("unterminated JSON object".into()));
        }
        if bytes[i] == b'}' {
            return Ok(ObjSpan { open_brace: start, close_brace: i, entries });
        }
        let key_start = i;
        let key_end = skip_string(bytes, key_start)?;
        let key_raw = std::str::from_utf8(&bytes[key_start..key_end]).map_err(|e| WiringError::Parse(e.to_string()))?;
        let key: String = serde_json::from_str(key_raw).map_err(|e| WiringError::Parse(e.to_string()))?;
        i = skip_ws_and_comments(bytes, key_end)?;
        if i >= bytes.len() || bytes[i] != b':' {
            return Err(WiringError::Parse(format!("expected ':' after key {key:?} at byte {i}")));
        }
        let val_start = skip_ws_and_comments(bytes, i + 1)?;
        let val_end = skip_value(bytes, val_start)?;
        let after_val = skip_ws_and_comments(bytes, val_end)?;
        if after_val >= bytes.len() {
            return Err(WiringError::Parse("unterminated JSON object".into()));
        }
        let trailing_comma = if bytes[after_val] == b',' {
            i = after_val + 1;
            Some(after_val)
        } else {
            i = after_val;
            None
        };
        entries.push(ObjEntry { key, key_start, val_start, val_end, trailing_comma });
        if trailing_comma.is_none() {
            if bytes[i] == b'}' {
                return Ok(ObjSpan { open_brace: start, close_brace: i, entries });
            }
            return Err(WiringError::Parse(format!("expected ',' or '}}' after value at byte {i}")));
        }
    }
}

/// Strip JSONC comments (`//`, `/* */`) and trailing commas into strict JSON.
pub fn strip_comments_and_trailing_commas(src: &str) -> Result<String, WiringError> {
    let body = src.strip_prefix('\u{FEFF}').unwrap_or(src);
    let bytes = body.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let n = bytes.len();
    while i < n {
        match bytes[i] {
            b'"' => {
                let end = skip_string(bytes, i)?;
                out.extend_from_slice(&bytes[i..end]);
                i = end;
            }
            b'/' if i + 1 < n && bytes[i + 1] == b'/' => {
                i += 2;
                while i < n && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < n && bytes[i + 1] == b'*' => {
                i += 2;
                let mut closed = false;
                while i + 1 < n {
                    if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        i += 2;
                        closed = true;
                        break;
                    }
                    if bytes[i] == b'\n' {
                        out.push(b'\n');
                    }
                    i += 1;
                }
                if !closed {
                    return Err(WiringError::Parse("unterminated block comment in JSONC".into()));
                }
            }
            b',' => {
                let next = skip_ws_and_comments(bytes, i + 1)?;
                if next < n && (bytes[next] == b'}' || bytes[next] == b']') {
                    // Drop trailing comma.
                    i += 1;
                } else {
                    out.push(b',');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|e| WiringError::Parse(e.to_string()))
}

pub fn parse_jsonc(src: &str) -> Result<Value, WiringError> {
    let stripped = strip_comments_and_trailing_commas(src)?;
    if stripped.trim().is_empty() {
        return Ok(Value::Object(serde_json::Map::new()));
    }
    serde_json::from_str(&stripped).map_err(|e| WiringError::Parse(format!("invalid JSONC: {e}")))
}

pub fn get_path(src: &str, path: &[&str]) -> Result<Option<Value>, WiringError> {
    let mut cur = parse_jsonc(src)?;
    for &seg in path {
        match cur {
            Value::Object(mut m) => match m.remove(seg) {
                Some(v) => cur = v,
                None => return Ok(None),
            },
            _ => return Ok(None),
        }
    }
    Ok(Some(cur))
}

fn format_value_at(val: &Value, indent_unit: &str, depth: usize, eol: &str) -> String {
    let pretty = serde_json::to_string_pretty(val).unwrap_or_else(|_| "null".into());
    if !pretty.contains('\n') {
        return pretty;
    }
    let prefix = indent_unit.repeat(depth);
    let mut lines = pretty.split('\n');
    let mut out = String::new();
    if let Some(first) = lines.next() {
        out.push_str(first);
    }
    for line in lines {
        out.push_str(eol);
        if indent_unit != "  " {
            // Re-indent serde_json's 2-space indentation to match document unit.
            let spaces = line.bytes().take_while(|&b| b == b' ').count();
            let levels = spaces / 2;
            out.push_str(&prefix);
            out.push_str(&indent_unit.repeat(levels));
            out.push_str(&line[spaces..]);
        } else {
            out.push_str(&prefix);
            out.push_str(line);
        }
    }
    out
}

fn wrap_nested(path: &[&str], value: &Value) -> Value {
    let mut cur = value.clone();
    for &seg in path.iter().rev() {
        let mut m = serde_json::Map::new();
        m.insert(seg.to_string(), cur);
        cur = Value::Object(m);
    }
    cur
}

fn line_indent_at(src: &str, offset: usize) -> String {
    let start = src[..offset].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let line = &src[start..offset];
    if line.bytes().all(|b| b == b' ' || b == b'\t') { line.to_string() } else { String::new() }
}

/// Insert or replace `value` at `path` inside a JSON/JSONC document while
/// preserving comments, formatting, sibling order, BOM, and line endings.
pub fn set_path(src: &str, path: &[&str], value: &Value) -> Result<String, WiringError> {
    if path.is_empty() {
        return Err(WiringError::Parse("empty JSON path".into()));
    }
    let (bom, body) = match src.strip_prefix('\u{FEFF}') {
        Some(rest) => ("\u{FEFF}", rest),
        None => ("", src),
    };
    let eol = line_ending(body);
    let indent_unit = detect_indent(body);
    let bytes = body.as_bytes();
    let root_start = skip_ws_and_comments(bytes, 0)?;
    if root_start >= bytes.len() {
        let wrapped = wrap_nested(path, value);
        let formatted = format_value_at(&wrapped, &indent_unit, 0, eol);
        return Ok(format!("{bom}{formatted}{eol}"));
    }
    if bytes[root_start] != b'{' {
        return Err(WiringError::Parse("root of config file must be a JSON object".into()));
    }
    let updated = set_in_object(body, root_start, path, value, &indent_unit, 0, eol)?;
    Ok(format!("{bom}{updated}"))
}

fn set_in_object(
    src: &str,
    obj_start: usize,
    path: &[&str],
    value: &Value,
    indent_unit: &str,
    depth: usize,
    eol: &str,
) -> Result<String, WiringError> {
    let bytes = src.as_bytes();
    let obj = parse_object(bytes, obj_start)?;
    let head = path[0];
    if let Some(entry) = obj.entries.iter().find(|e| e.key == head) {
        if path.len() == 1 {
            let entry_indent = line_indent_at(src, entry.key_start);
            let val_depth = if entry_indent.is_empty() { depth + 1 } else { entry_indent.len() / indent_unit.len().max(1) };
            let formatted = format_value_at(value, indent_unit, val_depth, eol);
            let mut out = String::with_capacity(src.len() + formatted.len());
            out.push_str(&src[..entry.val_start]);
            out.push_str(&formatted);
            out.push_str(&src[entry.val_end..]);
            return Ok(out);
        }
        // Descend if existing value is an object; otherwise replace with nested object.
        if bytes[entry.val_start] == b'{' {
            return set_in_object(src, entry.val_start, &path[1..], value, indent_unit, depth + 1, eol);
        }
        let nested = wrap_nested(&path[1..], value);
        let formatted = format_value_at(&nested, indent_unit, depth + 1, eol);
        let mut out = String::with_capacity(src.len() + formatted.len());
        out.push_str(&src[..entry.val_start]);
        out.push_str(&formatted);
        out.push_str(&src[entry.val_end..]);
        return Ok(out);
    }

    // Key does not exist: insert into this object.
    let nested = if path.len() == 1 { value.clone() } else { wrap_nested(&path[1..], value) };
    let key_json = serde_json::to_string(head).map_err(|e| WiringError::Parse(e.to_string()))?;

    let child_indent = obj
        .entries
        .last()
        .map(|e| line_indent_at(src, e.key_start))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| indent_unit.repeat(depth + 1));
    let val_depth = depth + 1;
    let formatted_val = format_value_at(&nested, indent_unit, val_depth, eol);

    if let Some(last) = obj.entries.last() {
        let same_line_closing = !src[obj.open_brace..obj.close_brace].contains('\n');
        if same_line_closing {
            // Single-line object like `{"a": 1}`.
            let insert_pos = last.trailing_comma.map(|c| c + 1).unwrap_or(last.val_end);
            let comma = if last.trailing_comma.is_some() { " " } else { ", " };
            let mut out = String::with_capacity(src.len() + formatted_val.len() + 16);
            out.push_str(&src[..insert_pos]);
            out.push_str(comma);
            out.push_str(&key_json);
            out.push_str(": ");
            out.push_str(&formatted_val);
            out.push_str(&src[insert_pos..]);
            return Ok(out);
        }
        // Multi-line object: add comma after last entry's value if missing,
        // preserve any inline comment on that line, then insert the new line.
        let mut out = String::with_capacity(src.len() + formatted_val.len() + 32);
        let anchor = if let Some(comma_pos) = last.trailing_comma {
            out.push_str(&src[..comma_pos + 1]);
            comma_pos + 1
        } else {
            out.push_str(&src[..last.val_end]);
            out.push(',');
            last.val_end
        };
        // Advance past rest of line (e.g. inline `// comment`) up to the line break.
        let rest = &src[anchor..obj.close_brace];
        let eol_offset = rest.find('\n').map(|p| anchor + p + 1);
        if let Some(next_line) = eol_offset {
            out.push_str(&src[anchor..next_line]);
            out.push_str(&child_indent);
            out.push_str(&key_json);
            out.push_str(": ");
            out.push_str(&formatted_val);
            out.push_str(eol);
            out.push_str(&src[next_line..]);
        } else {
            out.push_str(eol);
            out.push_str(&child_indent);
            out.push_str(&key_json);
            out.push_str(": ");
            out.push_str(&formatted_val);
            out.push_str(eol);
            out.push_str(&indent_unit.repeat(depth));
            out.push_str(&src[anchor..]);
        }
        return Ok(out);
    }

    // Empty object `{}` or `{ /* comment */ }`.
    let inner = &src[obj.open_brace + 1..obj.close_brace];
    let closing_indent = line_indent_at(src, obj.close_brace);
    let mut out = String::with_capacity(src.len() + formatted_val.len() + 32);
    out.push_str(&src[..obj.open_brace + 1]);
    if inner.trim().is_empty() {
        out.push_str(eol);
        out.push_str(&child_indent);
        out.push_str(&key_json);
        out.push_str(": ");
        out.push_str(&formatted_val);
        out.push_str(eol);
        out.push_str(&closing_indent);
        out.push_str(&src[obj.close_brace..]);
    } else {
        out.push_str(inner.trim_end_matches([' ', '\t']));
        if !inner.ends_with('\n') {
            out.push_str(eol);
        }
        out.push_str(&child_indent);
        out.push_str(&key_json);
        out.push_str(": ");
        out.push_str(&formatted_val);
        out.push_str(eol);
        out.push_str(&closing_indent);
        out.push_str(&src[obj.close_brace..]);
    }
    Ok(out)
}

/// Delete the entry at `path` from a JSON/JSONC document, returning `(new_src, removed)`.
pub fn del_path(src: &str, path: &[&str]) -> Result<(String, bool), WiringError> {
    if path.is_empty() {
        return Err(WiringError::Parse("empty JSON path".into()));
    }
    let (bom, body) = match src.strip_prefix('\u{FEFF}') {
        Some(rest) => ("\u{FEFF}", rest),
        None => ("", src),
    };
    let bytes = body.as_bytes();
    let root_start = skip_ws_and_comments(bytes, 0)?;
    if root_start >= bytes.len() {
        return Ok((src.to_string(), false));
    }
    if bytes[root_start] != b'{' {
        return Err(WiringError::Parse("root of config file must be a JSON object".into()));
    }
    let (updated, removed) = del_in_object(body, root_start, path)?;
    Ok((format!("{bom}{updated}"), removed))
}

fn del_in_object(src: &str, obj_start: usize, path: &[&str]) -> Result<(String, bool), WiringError> {
    let bytes = src.as_bytes();
    let obj = parse_object(bytes, obj_start)?;
    let head = path[0];
    let Some(idx) = obj.entries.iter().position(|e| e.key == head) else {
        return Ok((src.to_string(), false));
    };
    let entry = &obj.entries[idx];
    if path.len() > 1 {
        if bytes[entry.val_start] != b'{' {
            return Ok((src.to_string(), false));
        }
        return del_in_object(src, entry.val_start, &path[1..]);
    }

    // Determine exact byte range to remove.
    let line_start = src[..entry.key_start].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let only_ws_before = src[line_start..entry.key_start].bytes().all(|b| b == b' ' || b == b'\t');
    let rm_start = if only_ws_before { line_start } else { entry.key_start };

    let mut rm_end = entry.trailing_comma.map(|c| c + 1).unwrap_or(entry.val_end);
    // If the rest of this line is only horizontal whitespace + newline, consume it too.
    if only_ws_before {
        let mut j = rm_end;
        while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'\r' && j + 1 < bytes.len() && bytes[j + 1] == b'\n' {
            rm_end = j + 2;
        } else if j < bytes.len() && bytes[j] == b'\n' {
            rm_end = j + 1;
        }
    }

    let mut out = String::with_capacity(src.len());
    // If deleting the last entry and the previous entry has a trailing comma,
    // remove that comma so the output stays valid strict JSON as well as JSONC.
    if idx + 1 == obj.entries.len()
        && idx > 0
        && let Some(prev_comma) = obj.entries[idx - 1].trailing_comma
    {
        out.push_str(&src[..prev_comma]);
        out.push_str(&src[prev_comma + 1..rm_start]);
    } else {
        out.push_str(&src[..rm_start]);
    }
    out.push_str(&src[rm_end..]);
    Ok((out, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preserves_comments_urls_and_trailing_commas() {
        let src = "\u{FEFF}// header comment\n{\n  /* block */\n  \"url\": \"http://example.com//not-comment\",\n  \"keep\": true, // inline comment\n}\n";
        let updated = set_path(src, &["env", "ANTHROPIC_BASE_URL"], &json!("http://127.0.0.1:8787")).expect("set");
        assert!(updated.starts_with('\u{FEFF}'));
        assert!(updated.contains("// header comment"));
        assert!(updated.contains("/* block */"));
        assert!(updated.contains("// inline comment"));
        assert!(updated.contains("\"url\": \"http://example.com//not-comment\""));
        assert_eq!(get_path(&updated, &["env", "ANTHROPIC_BASE_URL"]).expect("get"), Some(json!("http://127.0.0.1:8787")));
        assert_eq!(get_path(&updated, &["keep"]).expect("get"), Some(json!(true)));
    }

    #[test]
    fn updates_and_deletes_without_touching_siblings() {
        let src = "{\n  // keep me\n  \"a\": 1,\n  \"b\": \"old\",\n  \"c\": 3\n}\n";
        let updated = set_path(src, &["b"], &json!("new")).expect("set");
        assert!(updated.contains("// keep me"));
        assert!(updated.contains("\"a\": 1,"));
        assert!(updated.contains("\"b\": \"new\","));
        assert!(updated.contains("\"c\": 3"));

        let (deleted, removed) = del_path(&updated, &["c"]).expect("del");
        assert!(removed);
        assert!(deleted.contains("// keep me"));
        assert_eq!(get_path(&deleted, &["b"]).expect("get"), Some(json!("new")));
        assert_eq!(get_path(&deleted, &["c"]).expect("get"), None);
        // Should be valid strict JSON (no trailing comma left after b).
        serde_json::from_str::<Value>(&strip_comments_and_trailing_commas(&deleted).expect("strip")).expect("valid");
    }

    #[test]
    fn preserves_crlf() {
        let src = "{\r\n  \"a\": 1\r\n}\r\n";
        let updated = set_path(src, &["b"], &json!(2)).expect("set");
        assert!(updated.contains("\r\n  \"b\": 2\r\n"));
        assert!(!updated.replace("\r\n", "").contains('\n'));
    }
}
