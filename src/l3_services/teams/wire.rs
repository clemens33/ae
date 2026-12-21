//! Bounded, pure decoding of a gateway response and its continuation cursor.

use std::collections::BTreeSet;

use crate::json::{self, Value};

use super::{FailureKind, Page, settings::absolute_uri};

// A full page has 50 * 20,000 Unicode scalars. A non-BMP scalar can take 14
// bytes after escaping twice, and the envelope can carry two copies of the
// result text. 32 MiB admits the resulting ~28 MB plus the other fields.
pub(super) const RESPONSE_CAP: usize = 32 * 1024 * 1024;
const CURSOR_CAP: usize = 4096;

/// Decode exactly one JSON-RPC response, either directly or in one SSE event.
/// The result is the inner tool text, including a possible tool error frame.
///
/// # Errors
/// An oversized body, malformed envelope, or JSON-RPC error object.
#[doc(hidden)]
pub fn read_envelope(body: &[u8], sse: bool) -> Result<String, FailureKind> {
    if body.len() > RESPONSE_CAP {
        return Err(FailureKind::TooLarge);
    }
    let body = std::str::from_utf8(body).map_err(|_| FailureKind::Malformed)?;
    let text = if sse {
        sse_data(body).ok_or(FailureKind::Malformed)?
    } else {
        body
    };
    let value = json::parse(text).map_err(|_| FailureKind::Malformed)?;
    if !unique_keys(&value)
        || value.get_str("jsonrpc") != Some("2.0")
        || value.get("id") != Some(&Value::Num(1))
    {
        return Err(FailureKind::Malformed);
    }
    match (value.get("result"), value.get("error")) {
        (Some(result), None) => tool_text(result)
            .map(ToOwned::to_owned)
            .ok_or(FailureKind::Malformed),
        (None, Some(Value::Obj(_))) => Err(FailureKind::Rpc),
        _ => Err(FailureKind::Malformed),
    }
}

fn sse_data(body: &str) -> Option<&str> {
    let mut lines = body
        .strip_suffix('\n')?
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line));
    let event = sse_field(lines.next()?, "event:")?;
    let data = sse_field(lines.next()?, "data:")?;
    if event == "message" && lines.next() == Some("") && lines.next().is_none() {
        Some(data)
    } else {
        None
    }
}

fn sse_field<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    // CRLF has already been removed. A lone CR would split an SSE field.
    if line.contains('\r') {
        return None;
    }
    let value = line.strip_prefix(name)?;
    Some(value.strip_prefix(' ').unwrap_or(value))
}

fn tool_text(result: &Value) -> Option<&str> {
    let Value::Arr(content) = result.get("content")? else {
        return None;
    };
    let [item] = content.as_slice() else {
        return None;
    };
    if item.get_str("type") != Some("text") {
        return None;
    }
    let text = item.get_str("text")?;
    if let Some(structured) = result.get("structuredContent")
        && structured.get_str("result") != Some(text)
    {
        return None;
    }
    Some(text)
}

// The base parser bounds nesting, but keeps duplicate object keys. A caller
// here must not choose one of two contradictory envelope or profile fields.
fn unique_keys(value: &Value) -> bool {
    match value {
        Value::Arr(items) => items.iter().all(unique_keys),
        Value::Obj(fields) => {
            let mut keys = BTreeSet::new();
            fields
                .iter()
                .all(|(key, value)| keys.insert(key) && unique_keys(value))
        }
        _ => true,
    }
}

fn retry_seconds(text: &str) -> u64 {
    let Some((_, tail)) = text.split_once("Retry after ") else {
        return 60;
    };
    let Some((digits, _)) = tail.split_once(" seconds.") else {
        return 60;
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return 60;
    }
    let seconds = digits.bytes().fold(0_u64, |number, digit| {
        number
            .saturating_mul(10)
            .saturating_add(u64::from(digit - b'0'))
    });
    if seconds == 0 {
        60
    } else {
        seconds.min(86_400)
    }
}

fn tool_failure(text: &str, tool: &str) -> FailureKind {
    let Some(reason) = text
        .strip_prefix("Tool '")
        .and_then(|tail| tail.strip_prefix(tool))
        .and_then(|tail| tail.strip_prefix("' returned an error:\n"))
    else {
        return FailureKind::RefusedUnknown;
    };
    match reason
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().next())
    {
        Some("credential_missing" | "upstream_auth_failed") => FailureKind::Auth,
        Some("not_found" | "permission_denied") => FailureKind::Target,
        Some("rate_limited") => FailureKind::RateLimited(retry_seconds(reason)),
        Some("invalid_argument") => FailureKind::InvalidArgument,
        Some("upstream_error") => FailureKind::Transport,
        _ => FailureKind::RefusedUnknown,
    }
}

pub(super) fn tool_result(text: &str, tool: &str) -> Result<Value, FailureKind> {
    match json::parse(text) {
        Ok(value) if unique_keys(&value) => Ok(value),
        Ok(_) => Err(FailureKind::Malformed),
        // JSON-looking unparseable text is treated as a damaged success, so
        // the worker uses backoff. An unknown plain refusal halts sending.
        Err(_) if text.trim_start().starts_with(['{', '[']) => Err(FailureKind::Malformed),
        Err(_) => Err(tool_failure(text, tool)),
    }
}

pub(super) fn result_id(value: &Value) -> Result<String, FailureKind> {
    value
        .get_str("id")
        .filter(|id| !id.trim().is_empty())
        .map(ToOwned::to_owned)
        .ok_or(FailureKind::Malformed)
}

pub(super) fn result_page(value: &Value) -> Result<Page, FailureKind> {
    let Some(Value::Arr(items)) = value.get("items") else {
        return Err(FailureKind::Malformed);
    };
    let (truncated, cursor) = match (value.get("truncated"), value.get("cursor")) {
        (Some(Value::Bool(true)), Some(Value::Str(cursor))) if !cursor.is_empty() => {
            (true, Some(cursor.clone()))
        }
        (Some(Value::Bool(false)), None | Some(Value::Null)) => (false, None),
        _ => return Err(FailureKind::Malformed),
    };
    Ok(Page {
        items: items.clone(),
        truncated,
        cursor,
    })
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(text: &str) -> Option<Vec<u8>> {
    let mut decoded = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        decoded.push(if byte == b'%' {
            (hex(bytes.next()?)? << 4) | hex(bytes.next()?)?
        } else {
            byte
        });
    }
    (!decoded.iter().any(u8::is_ascii_control)).then_some(decoded)
}

fn path_component(text: &str) -> Option<String> {
    let decoded = String::from_utf8(percent_decode(text)?).ok()?;
    if decoded.is_empty()
        || matches!(decoded.as_str(), "." | "..")
        || decoded.contains(['/', '\\'])
        || decoded.chars().any(char::is_control)
    {
        return None;
    }
    Some(decoded)
}

/// Check the cursor's path against the configured pair. Origin validation is
/// done by the connector. The caller must pass the original cursor unchanged.
/// This pure predicate is also a fuzz entry point.
#[doc(hidden)]
#[must_use]
pub fn cursor_matches(cursor: &str, team: &str, channel: &str) -> bool {
    if cursor.len() > CURSOR_CAP {
        return false;
    }
    let Some(uri) = absolute_uri(cursor).filter(|uri| uri.scheme_str() == Some("https")) else {
        return false;
    };
    if let Some(query) = uri.query()
        && percent_decode(query).is_none()
    {
        return false;
    }
    let Some(path) = uri.path().strip_prefix('/') else {
        return false;
    };
    // Split BEFORE decoding so an encoded slash cannot create a path segment.
    let Some(parts) = path
        .split('/')
        .map(path_component)
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let parts: Vec<_> = parts.iter().map(String::as_str).collect();
    parts.ends_with(&["teams", team, "channels", channel, "messages"])
        && parts.iter().filter(|part| **part == "teams").count() == 1
        && parts.iter().filter(|part| **part == "channels").count() == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_cap_accepts_exactly_32_mib() {
        let mut body =
            br#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"ok"}]}}"#
                .to_vec();
        let limit = 32 * 1024 * 1024;
        body.resize(limit, b' ');
        assert_eq!(read_envelope(&body, false), Ok("ok".to_owned()));
        body.push(b' ');
        assert_eq!(read_envelope(&body, false), Err(FailureKind::TooLarge));
    }

    #[test]
    fn envelope_refuses_duplicate_keys_inside_content_array() {
        let valid =
            br#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"ok"}]}}"#;
        assert_eq!(read_envelope(valid, false), Ok("ok".to_owned()));
        let repeated = br#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"ok","text":"another"}]}}"#;
        assert_eq!(read_envelope(repeated, false), Err(FailureKind::Malformed));
    }

    #[test]
    fn damaged_json_success_uses_malformed_classification() {
        let tool = "example__list";
        for damaged in [" \t{", "\n["] {
            assert_eq!(tool_result(damaged, tool), Err(FailureKind::Malformed));
        }
        assert_eq!(
            tool_result("unexpected plain refusal", tool),
            Err(FailureKind::RefusedUnknown)
        );
        assert_eq!(tool_result("{}", tool), Ok(Value::Obj(Vec::new())));
    }

    #[test]
    fn decoded_path_component_refuses_delimiters_dots_and_controls() {
        for invalid in ["", ".", "..", "%2e%2e", "a%2fb", "a%5Cb", "a%C2%85b"] {
            assert_eq!(path_component(invalid), None, "{invalid}");
        }
        assert_eq!(
            path_component("19%3Aexample%40thread"),
            Some("19:example@thread".to_owned())
        );
    }

    #[test]
    fn cursor_cap_accepts_exactly_four_kibibytes() {
        let prefix =
            "https://example.test/teams/example-team/channels/example-channel/messages?next=";
        let mut cursor = format!("{prefix}{}", "x".repeat(4096 - prefix.len()));
        assert_eq!(cursor.len(), 4096);
        assert!(cursor_matches(&cursor, "example-team", "example-channel"));
        cursor.push('x');
        assert!(!cursor_matches(&cursor, "example-team", "example-channel"));
    }
}
