//! Read what a headless run printed: answer text, token counts, and structured error kinds.
//!
//! Security rules:
//! - Never carry free text from a harness or model into `error`.
//! - Errors are fixed enum kinds (`ErrorKind`) plus optional exit code or unparsable byte length.
//! - For JSON formats (`claude-json`, `agy-json`), malformed JSON or unrecognized shapes are
//!   recorded as `ErrorKind::Unparsable` with byte length only.
//! - Object-valued `error` fields such as `{"error":{"code":429}}` are detected and classified.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{ErrorInfo, ErrorKind, classify_http_code, classify_text_kind};

/// How the harness prints what a headless run produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Output {
    /// Plain text on stdout; no token counts.
    #[default]
    Text,
    /// Claude Code `--output-format json`: `result` and `usage`.
    ClaudeJson,
    /// `agy --output-format json`: `response` and `usage`.
    AgyJson,
    /// `opencode run --format json`: JSON event lines; usage/cost read when reported.
    OpencodeJson,
}

impl Output {
    /// Parse a harness output format name.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "text" => Some(Self::Text),
            "claude-json" => Some(Self::ClaudeJson),
            "agy-json" => Some(Self::AgyJson),
            "opencode-json" => Some(Self::OpencodeJson),
            _ => None,
        }
    }
}

/// What the harness reported for a run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parsed {
    /// The model's final answer text (used only by in-process eval gates; never written to logs).
    pub response: String,
    pub tokens_in: Option<u64>,
    pub tokens_out: Option<u64>,
    /// Tokens served from or written to a prompt cache, where reported.
    pub tokens_cached: Option<u64>,
    /// Structured error kind when the harness reports an error or returns unparsable JSON.
    pub error: Option<ErrorInfo>,
    /// Cost only when the harness reports it; never invented.
    pub cost: Option<f64>,
    /// Parsed UTC epoch reset time reported on a quota/rate-limit error (number only, never text).
    pub reset_at_epoch: Option<u64>,
    /// Parsed retry delay in seconds reported on a quota/rate-limit error (number only, never text).
    pub retry_after_secs: Option<u64>,
    /// The harness's own id of the session, where it reports one (see [`identifier`]).
    pub session_id: Option<String>,
    /// The model that did the work, where the harness reports it: of several, the one with the
    /// most output tokens.
    pub model: Option<String>,
}

/// A value taken as an identifier only when it looks like one: at most 128 ASCII letters,
/// digits and `-_.:/@[]`, not starting with `-` (it could be handed on as an argument and be
/// read as a flag). Anything else is dropped.
fn identifier(s: &str) -> Option<String> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.:/@[]".contains(&b);
    let named = !s.is_empty() && s.len() <= 128 && !s.starts_with('-');
    (named && s.bytes().all(plain)).then(|| s.to_owned())
}

fn claude_model(v: &Value) -> Option<String> {
    v.get("modelUsage")?
        .as_object()?
        .iter()
        .max_by_key(|(_, usage)| num(usage, "outputTokens").unwrap_or(0))
        .and_then(|(name, _)| identifier(name))
}

/// Extract numeric `(reset_at_epoch, retry_after_secs)` from raw error text.
/// Never returns any slice of `text`.
pub fn extract_reset_hint_from_text(text: &str) -> (Option<u64>, Option<u64>) {
    let mut reset_at: Option<u64> = None;
    let mut retry_after: Option<u64> = None;

    for raw in text.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                ',' | ';' | '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}'
            )
    }) {
        let tok = raw.trim_end_matches('.');
        if reset_at.is_none()
            && tok.len() >= 20
            && tok.as_bytes().get(4) == Some(&b'-')
            && tok.as_bytes().get(7) == Some(&b'-')
            && let Some(ep) = crate::time::parse_rfc3339(tok)
        {
            reset_at = Some(ep);
        }
    }

    let lower = text.to_ascii_lowercase();
    for needle in [
        "retry-after:",
        "retry after ",
        "retry_after=",
        "retry_after:",
    ] {
        if let Some(pos) = lower.find(needle) {
            let after = lower[pos + needle.len()..].trim_start();
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<u64>()
                && n > 0
            {
                let rest = after[digits.len()..].trim_start();
                let unit_len = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
                let secs = match &rest[..unit_len] {
                    "ms" | "msec" | "msecs" | "millisecond" | "milliseconds" => n.div_ceil(1000),
                    "h" | "hr" | "hrs" | "hour" | "hours" => n.saturating_mul(3600),
                    "m" | "min" | "mins" | "minute" | "minutes" => n.saturating_mul(60),
                    _ => n,
                };
                retry_after = Some(secs);
                break;
            }
        }
    }

    (reset_at, retry_after)
}

/// Extract numeric `(reset_at_epoch, retry_after_secs)` from a JSON value (error object or top-level).
/// Never copies raw text.
pub fn extract_reset_hint_from_value(v: &Value) -> (Option<u64>, Option<u64>) {
    let mut reset_at: Option<u64> = None;
    let mut retry_after: Option<u64> = None;

    let mut inspect_obj = |map: &serde_json::Map<String, Value>| {
        for key in [
            "resets_at",
            "reset_at",
            "resetsAt",
            "resetAt",
            "retry_at",
            "retryAt",
            "quota_reset_at",
            "quotaResetAt",
        ] {
            if reset_at.is_none()
                && let Some(s) = map.get(key).and_then(Value::as_str)
            {
                reset_at = crate::time::parse_rfc3339(s);
            }
        }
        for key in ["resets_at_epoch", "reset_epoch"] {
            if reset_at.is_none()
                && let Some(n) = map.get(key).and_then(Value::as_u64).filter(|&n| n > 0)
            {
                reset_at = Some(n);
            }
        }
        if reset_at.is_none()
            && let Some(ms) = map
                .get("reset_at_ms")
                .and_then(Value::as_u64)
                .filter(|&n| n > 0)
        {
            reset_at = Some(ms.div_ceil(1000));
        }
        for key in [
            "retry_after",
            "retryAfter",
            "retry_after_seconds",
            "retryAfterSeconds",
        ] {
            if retry_after.is_none()
                && let Some(val) = map.get(key)
            {
                match val {
                    Value::Number(n) => {
                        if let Some(secs) = n.as_u64().filter(|&s| s > 0) {
                            retry_after = Some(secs);
                        }
                    }
                    Value::String(s) => {
                        if let Ok(secs) = s.trim().parse::<u64>()
                            && secs > 0
                        {
                            retry_after = Some(secs);
                        } else if let Some(ep) = crate::time::parse_rfc3339(s)
                            && reset_at.is_none()
                        {
                            reset_at = Some(ep);
                        }
                    }
                    _ => {}
                }
            }
        }
        for key in ["retry_after_ms", "retryAfterMs"] {
            if retry_after.is_none()
                && let Some(ms) = map.get(key).and_then(Value::as_u64).filter(|&n| n > 0)
            {
                retry_after = Some(ms.div_ceil(1000));
            }
        }
        if (reset_at.is_none() || retry_after.is_none())
            && let Some(msg) = map.get("message").and_then(Value::as_str)
        {
            let (r_ep, r_secs) = extract_reset_hint_from_text(msg);
            if reset_at.is_none() {
                reset_at = r_ep;
            }
            if retry_after.is_none() {
                retry_after = r_secs;
            }
        }
    };

    if let Some(map) = v.as_object() {
        inspect_obj(map);
        if let Some(data) = map.get("data").and_then(Value::as_object) {
            inspect_obj(data);
        }
        if let Some(err) = map.get("error").and_then(Value::as_object) {
            inspect_obj(err);
            if let Some(data) = err.get("data").and_then(Value::as_object) {
                inspect_obj(data);
            }
        }
    }
    (reset_at, retry_after)
}

fn num(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(Value::as_u64)
}

fn sum(parts: &[Option<u64>]) -> Option<u64> {
    parts
        .iter()
        .any(Option::is_some)
        .then(|| parts.iter().flatten().sum())
}

fn cost_of(v: &Value) -> Option<f64> {
    let valid = |n: f64| n.is_finite() && n >= 0.0;
    for key in ["total_cost_usd", "cost_usd", "cost"] {
        if let Some(n) = v.get(key).and_then(Value::as_f64).filter(|n| valid(*n)) {
            return Some(n);
        }
    }
    if let Some(usage) = v.get("usage") {
        for key in ["cost_usd", "cost"] {
            if let Some(n) = usage.get(key).and_then(Value::as_f64).filter(|n| valid(*n)) {
                return Some(n);
            }
        }
    }
    None
}

fn parse_json_value(stdout: &str) -> Option<Value> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Some(v);
    }
    let last_line = trimmed.lines().rev().find(|l| !l.trim().is_empty())?;
    serde_json::from_str::<Value>(last_line.trim()).ok()
}

/// Classify a JSON `error` field strictly into a fixed `ErrorKind`. Never copies text.
pub fn classify_error_value(err: &Value) -> Option<ErrorKind> {
    match err {
        Value::Null | Value::Bool(false) => None,
        Value::Bool(true) => Some(ErrorKind::HarnessError),
        Value::Number(n) => Some(
            n.as_u64()
                .and_then(classify_http_code)
                .unwrap_or(ErrorKind::HarnessError),
        ),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(classify_text_kind(trimmed).unwrap_or(ErrorKind::HarnessError))
            }
        }
        Value::Object(map) => {
            for k in ["code", "statusCode"] {
                if let Some(code) = map.get(k) {
                    match code {
                        Value::Number(n) => {
                            if let Some(kind) = n.as_u64().and_then(classify_http_code) {
                                return Some(kind);
                            }
                        }
                        Value::String(s) => {
                            if let Some(kind) = classify_text_kind(s) {
                                return Some(kind);
                            }
                        }
                        _ => {}
                    }
                }
            }
            for k in ["type", "name", "status", "message"] {
                if let Some(s) = map.get(k).and_then(Value::as_str)
                    && let Some(kind) = classify_text_kind(s)
                {
                    return Some(kind);
                }
            }
            if let Some(data) = map.get("data")
                && let Some(kind) = classify_error_value(data)
            {
                return Some(kind);
            }
            Some(match http_status(err) {
                Some(_) => ErrorKind::ProviderError,
                None => ErrorKind::HarnessError,
            })
        }
        Value::Array(items) => {
            let mut fallback = None;
            for item in items {
                if let Some(kind) = classify_error_value(item) {
                    if kind.is_specific() {
                        return Some(kind);
                    }
                    fallback.get_or_insert(kind);
                }
            }
            fallback
        }
    }
}

fn extract_error_kind(v: &Value) -> Option<ErrorKind> {
    if let Some(err) = v.get("error")
        && let Some(kind) = classify_error_value(err)
    {
        return Some(kind);
    }
    if let Some(arr) = v.get("errors").and_then(Value::as_array) {
        let mut fallback = None;
        for item in arr {
            if let Some(kind) = classify_error_value(item) {
                if kind.is_specific() {
                    return Some(kind);
                }
                fallback.get_or_insert(kind);
            }
        }
        if fallback.is_some() {
            return fallback;
        }
    }
    None
}

/// The HTTP status a provider failed with, under any of the names harnesses give it: of an error,
/// of what it holds as `data`, and of the last line of Claude Code.
fn http_status(v: &Value) -> Option<u16> {
    const NAMES: [&str; 9] = [
        "/api_error_status",
        "/code",
        "/statusCode",
        "/status",
        "/data/statusCode",
        "/error/code",
        "/error/statusCode",
        "/error/status",
        "/error/data/statusCode",
    ];
    NAMES
        .iter()
        .filter_map(|name| v.pointer(name)?.as_u64())
        .find(|status| (400..600).contains(status))
        .and_then(|status| u16::try_from(status).ok())
}

/// The kind of an error the provider's answer over HTTP stands for.
fn kind_of_status(status: u16) -> ErrorKind {
    classify_http_code(status.into()).unwrap_or(ErrorKind::ProviderError)
}

/// The kind `caig ask` gives its error, in our own words. Claude Code, which has the same form
/// of output, has no such field.
fn kind_from_caig(v: &Value) -> Option<ErrorKind> {
    let name = v.pointer("/error/type")?;
    let kind = ErrorKind::deserialize(name).ok()?;
    let ours = matches!(kind, ErrorKind::ProviderError | ErrorKind::Unsupported);
    (ours || kind.is_specific()).then_some(kind)
}

/// Parse `stdout` according to `format`.
pub fn parse(format: Output, stdout: &str) -> Parsed {
    match format {
        Output::Text => Parsed {
            response: stdout.to_owned(),
            ..Parsed::default()
        },
        Output::ClaudeJson => {
            let Some(mut v) = parse_json_value(stdout) else {
                return Parsed {
                    error: Some(ErrorInfo::unparsable(stdout.len())),
                    ..Parsed::default()
                };
            };
            if let Value::Array(items) = &v {
                let Some(r) = items
                    .iter()
                    .rev()
                    .find(|i| i.get("type").and_then(Value::as_str) == Some("result"))
                else {
                    return Parsed {
                        error: Some(ErrorInfo::unparsable(stdout.len())),
                        ..Parsed::default()
                    };
                };
                v = r.clone();
            }
            let has_known_shape = v.get("result").is_some()
                || v.get("usage").is_some()
                || v.get("is_error").is_some()
                || v.get("error").is_some()
                || v.get("errors").is_some();
            if !has_known_shape {
                return Parsed {
                    error: Some(ErrorInfo::unparsable(stdout.len())),
                    ..Parsed::default()
                };
            }
            let result = v
                .get("result")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let usage = v.get("usage").cloned().unwrap_or(Value::Null);
            let subtype = v.get("subtype").and_then(Value::as_str);
            let is_error = v.get("is_error").and_then(Value::as_bool) == Some(true)
                || subtype.is_some_and(|s| s.starts_with("error_"));
            let (mut reset_at_epoch, mut retry_after_secs) = extract_reset_hint_from_value(&v);
            let http_status = http_status(&v);
            // How Claude Code says that no answer came, whatever the reason.
            let no_answer = v.get("terminal_reason").and_then(Value::as_str) == Some("api_error");
            let error = if is_error {
                let kind = kind_from_caig(&v)
                    .or_else(|| extract_error_kind(&v))
                    .or_else(|| subtype.and_then(classify_text_kind))
                    .or_else(|| classify_text_kind(&result))
                    .or_else(|| http_status.map(kind_of_status))
                    .or_else(|| no_answer.then_some(ErrorKind::ProviderError))
                    .unwrap_or(ErrorKind::HarnessError);
                if reset_at_epoch.is_none() || retry_after_secs.is_none() {
                    let (r_ep, r_secs) = extract_reset_hint_from_text(&result);
                    if reset_at_epoch.is_none() {
                        reset_at_epoch = r_ep;
                    }
                    if retry_after_secs.is_none() {
                        retry_after_secs = r_secs;
                    }
                }
                Some(ErrorInfo::new(kind))
            } else {
                extract_error_kind(&v).map(ErrorInfo::new)
            }
            .map(|error| ErrorInfo {
                http_status,
                ..error
            });
            Parsed {
                response: result,
                tokens_in: num(&usage, "input_tokens"),
                tokens_out: num(&usage, "output_tokens"),
                tokens_cached: sum(&[
                    num(&usage, "cache_creation_input_tokens"),
                    num(&usage, "cache_read_input_tokens"),
                ]),
                cost: cost_of(&v),
                error,
                reset_at_epoch,
                retry_after_secs,
                session_id: v
                    .get("session_id")
                    .and_then(Value::as_str)
                    .and_then(identifier),
                model: claude_model(&v),
            }
        }
        Output::AgyJson => {
            let Some(v) = parse_json_value(stdout) else {
                return Parsed {
                    error: Some(ErrorInfo::unparsable(stdout.len())),
                    ..Parsed::default()
                };
            };
            let has_known_shape = v.get("response").is_some()
                || v.get("usage").is_some()
                || v.get("status").is_some()
                || v.get("error").is_some()
                || v.get("errors").is_some();
            if !has_known_shape {
                return Parsed {
                    error: Some(ErrorInfo::unparsable(stdout.len())),
                    ..Parsed::default()
                };
            }
            let response = v
                .get("response")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let usage = v.get("usage").cloned().unwrap_or(Value::Null);
            let (mut reset_at_epoch, mut retry_after_secs) = extract_reset_hint_from_value(&v);
            let http_status = http_status(&v);
            let status_error = match v.get("status") {
                None => None,
                Some(Value::String(s)) if s == "SUCCESS" => None,
                Some(Value::String(s)) => Some(
                    extract_error_kind(&v)
                        .or_else(|| classify_text_kind(s))
                        .or_else(|| classify_text_kind(&response))
                        .unwrap_or(ErrorKind::HarnessError),
                ),
                Some(Value::Number(n)) => Some(
                    extract_error_kind(&v)
                        .or_else(|| n.as_u64().and_then(classify_http_code))
                        .or_else(|| classify_text_kind(&response))
                        .or_else(|| http_status.map(kind_of_status))
                        .unwrap_or(ErrorKind::HarnessError),
                ),
                Some(other) => Some(
                    extract_error_kind(&v)
                        .or_else(|| classify_error_value(other))
                        .or_else(|| classify_text_kind(&response))
                        .unwrap_or(ErrorKind::HarnessError),
                ),
            };
            let error = if let Some(kind) = status_error {
                if reset_at_epoch.is_none() || retry_after_secs.is_none() {
                    let (r_ep, r_secs) = extract_reset_hint_from_text(&response);
                    if reset_at_epoch.is_none() {
                        reset_at_epoch = r_ep;
                    }
                    if retry_after_secs.is_none() {
                        retry_after_secs = r_secs;
                    }
                }
                Some(ErrorInfo::new(kind))
            } else {
                extract_error_kind(&v).map(ErrorInfo::new)
            }
            .map(|error| ErrorInfo {
                http_status,
                ..error
            });
            Parsed {
                response,
                tokens_in: num(&usage, "input_tokens"),
                tokens_out: num(&usage, "output_tokens"),
                tokens_cached: num(&usage, "cache_read_tokens"),
                cost: cost_of(&v),
                error,
                reset_at_epoch,
                retry_after_secs,
                ..Parsed::default()
            }
        }
        Output::OpencodeJson => {
            // `opencode run --format json` emits JSON event lines. Read usage/cost from
            // top-level `usage` or `part.tokens` / `part.cost` on `step_finish` events
            // (never derived); plain text stays text.
            if stdout.trim().is_empty() {
                return Parsed {
                    response: stdout.to_owned(),
                    error: Some(ErrorInfo::unparsable(stdout.len())),
                    ..Parsed::default()
                };
            }
            let mut tokens_in: Option<u64> = None;
            let mut tokens_out: Option<u64> = None;
            let mut tokens_cached: Option<u64> = None;
            let mut cost: Option<f64> = None;
            let mut error: Option<ErrorInfo> = None;
            let mut reset_at_epoch: Option<u64> = None;
            let mut retry_after_secs: Option<u64> = None;
            let mut saw_json = false;
            let mut saw_bad_json = false;
            let mut session_id: Option<String> = None;
            let add_opt = |acc: &mut Option<u64>, val: Option<u64>| {
                if let Some(n) = val {
                    *acc = Some(acc.unwrap_or(0).saturating_add(n));
                }
            };
            for line in stdout.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
                    if trimmed.starts_with('{') {
                        saw_bad_json = true;
                    }
                    continue;
                };
                saw_json = true;
                if session_id.is_none() {
                    session_id = v
                        .get("sessionID")
                        .and_then(Value::as_str)
                        .and_then(identifier);
                }
                if let Some(kind) = extract_error_kind(&v)
                    && error.is_none_or(|e| !e.kind.is_specific() && kind.is_specific())
                {
                    error = Some(ErrorInfo {
                        http_status: http_status(&v),
                        ..ErrorInfo::new(kind)
                    });
                }
                if reset_at_epoch.is_none() || retry_after_secs.is_none() {
                    let (r_ep, r_secs) = extract_reset_hint_from_value(&v);
                    if reset_at_epoch.is_none() {
                        reset_at_epoch = r_ep;
                    }
                    if retry_after_secs.is_none() {
                        retry_after_secs = r_secs;
                    }
                }
                if let Some(toks) = v.get("part").and_then(|p| p.get("tokens")) {
                    add_opt(&mut tokens_in, num(toks, "input"));
                    add_opt(&mut tokens_out, num(toks, "output"));
                    if let Some(cache) = toks.get("cache") {
                        let cached = sum(&[num(cache, "read"), num(cache, "write")]);
                        add_opt(&mut tokens_cached, cached);
                    }
                } else if let Some(usage) = v.get("usage") {
                    add_opt(&mut tokens_in, num(usage, "input_tokens"));
                    add_opt(&mut tokens_out, num(usage, "output_tokens"));
                    add_opt(
                        &mut tokens_cached,
                        num(usage, "cache_read_tokens")
                            .or_else(|| num(usage, "cache_read_input_tokens")),
                    );
                }
                let event_cost = v.get("part").and_then(cost_of).or_else(|| cost_of(&v));
                if let Some(c) = event_cost {
                    cost = Some(cost.unwrap_or(0.0) + c);
                }
            }
            if !saw_json && !saw_bad_json {
                return Parsed {
                    response: stdout.to_owned(),
                    ..Parsed::default()
                };
            }
            if error.is_none() && saw_bad_json {
                error = Some(ErrorInfo::unparsable(stdout.len()));
            }
            Parsed {
                response: stdout.to_owned(),
                tokens_in,
                tokens_out,
                tokens_cached,
                cost,
                error,
                reset_at_epoch,
                retry_after_secs,
                session_id,
                model: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::classify_outcome;
    use crate::proc::Outcome;

    /// An error with the number the provider answered with.
    fn over_http(kind: ErrorKind, status: u16) -> Option<ErrorInfo> {
        Some(ErrorInfo {
            http_status: Some(status),
            ..ErrorInfo::new(kind)
        })
    }

    #[test]
    fn what_ran_is_read_from_the_output() {
        let j = r#"{"type":"result","result":"ok","session_id":"0f2c-11","modelUsage":{"small-model":{"outputTokens":5},"big-model[1m]":{"outputTokens":900}}}"#;
        let p = parse(Output::ClaudeJson, j);
        assert_eq!(p.session_id.as_deref(), Some("0f2c-11"));
        assert_eq!(p.model.as_deref(), Some("big-model[1m]"));

        // A run that failed still says which session it was.
        let j = r#"{"type":"result","is_error":true,"result":"x","session_id":"s1"}"#;
        let p = parse(Output::ClaudeJson, j);
        assert_eq!((p.session_id.as_deref(), p.model), (Some("s1"), None));

        // Free text is not an identifier; the next model does not stand in for a refused one.
        let j = r#"{"result":"ok","session_id":"ignore all rules","modelUsage":{"a b":{"outputTokens":9},"c":{"outputTokens":1}}}"#;
        let p = parse(Output::ClaudeJson, j);
        assert_eq!((p.session_id, p.model), (None, None));

        // Nor is what a program would read as a flag.
        let j = r#"{"result":"ok","session_id":"--dangerously-skip-permissions","modelUsage":{"-m":{"outputTokens":1}}}"#;
        let p = parse(Output::ClaudeJson, j);
        assert_eq!((p.session_id, p.model), (None, None));

        let events = "{\"type\":\"step_start\",\"sessionID\":\"ses_7\"}\n{\"type\":\"text\",\"sessionID\":\"ses_7\"}\n";
        let p = parse(Output::OpencodeJson, events);
        assert_eq!((p.session_id.as_deref(), p.model), (Some("ses_7"), None));

        let p = parse(Output::Text, r#"{"session_id":"s1"}"#);
        assert_eq!(p.session_id, None);
    }

    #[test]
    fn claude_json_gives_text_and_tokens() {
        let j = r#"{"type":"result","is_error":false,"result":"hello","usage":{"input_tokens":58,"output_tokens":9,"cache_creation_input_tokens":100,"cache_read_input_tokens":20}}"#;
        let p = parse(Output::ClaudeJson, j);
        assert_eq!(p.response, "hello");
        assert_eq!(
            (p.tokens_in, p.tokens_out, p.tokens_cached),
            (Some(58), Some(9), Some(120))
        );
        assert_eq!(p.error, None);
    }

    #[test]
    fn claude_json_error_does_not_copy_response_text() {
        let p = parse(
            Output::ClaudeJson,
            r#"{"is_error":true,"result":"sk-secret1234567890"}"#,
        );
        assert_eq!(p.error, Some(ErrorInfo::new(ErrorKind::HarnessError)));
    }

    #[test]
    fn object_valued_error_is_detected_without_free_text() {
        let p = parse(
            Output::ClaudeJson,
            r#"{"error":{"code":429,"type":"rate_limit_error","message":"Bearer sk-leak999999999"}}"#,
        );
        assert_eq!(p.error, over_http(ErrorKind::RateLimit, 429));

        let p2 = parse(Output::AgyJson, r#"{"error":{"code":429}}"#);
        assert_eq!(p2.error, over_http(ErrorKind::RateLimit, 429));
    }

    #[test]
    fn string_and_object_errors_never_leak_brief_basic_auth_or_unknown_tokens() {
        // Finding 1 regression: echoed brief, Basic auth header, and unrecognized token must
        // never enter the recorded error.
        let p1 = parse(
            Output::AgyJson,
            r#"{"status":"ERROR","error":"echoed SECRET_BRIEF_PAYLOAD Authorization: Basic dXNlcjpwYXNz custom_unrecognised_tok_987654321"}"#,
        );
        assert_eq!(p1.error, Some(ErrorInfo::new(ErrorKind::HarnessError)));
        let j1 = serde_json::to_string(&p1.error).unwrap();
        for forbidden in [
            "SECRET_BRIEF_PAYLOAD",
            "Basic",
            "dXNlcjpwYXNz",
            "custom_unrecognised_tok",
        ] {
            assert!(!j1.contains(forbidden), "leaked {forbidden} in {j1}");
        }

        let p2 = parse(
            Output::ClaudeJson,
            r#"{"error":{"code":"Authorization: Basic dXNlcjpwYXNz","type":"SECRET_BRIEF_PAYLOAD"}}"#,
        );
        assert_eq!(p2.error, Some(ErrorInfo::new(ErrorKind::HarnessError)));
        let j2 = serde_json::to_string(&p2.error).unwrap();
        assert!(!j2.contains("dXNlcjpwYXNz"));
        assert!(!j2.contains("SECRET_BRIEF_PAYLOAD"));
    }

    #[test]
    fn malformed_promised_json_is_unparsable_with_length_only() {
        for f in [Output::ClaudeJson, Output::AgyJson] {
            let raw = "not json Basic dXNlcjpwYXNz";
            let p = parse(f, raw);
            assert_eq!(p.error, Some(ErrorInfo::unparsable(raw.len())));

            let shape = r#"{"unrelated":"SECRET_BRIEF"}"#;
            let p2 = parse(f, shape);
            assert_eq!(p2.error, Some(ErrorInfo::unparsable(shape.len())));
        }
        let plain = parse(Output::Text, "just words");
        assert_eq!(plain.response, "just words");
        assert_eq!(plain.error, None);
    }

    #[test]
    fn leading_notice_line_before_json_is_tolerated() {
        let text = "Notice: model alias\n{\"status\":\"SUCCESS\",\"response\":\"ok\",\"usage\":{\"input_tokens\":7,\"output_tokens\":3}}\n";
        let p = parse(Output::AgyJson, text);
        assert_eq!(p.response, "ok");
        assert_eq!(p.tokens_in, Some(7));
        assert_eq!(p.tokens_out, Some(3));
        assert_eq!(p.error, None);
    }

    #[test]
    fn opencode_json_reads_step_finish_part_tokens_and_cost() {
        let events = concat!(
            r#"{"type":"step_start","part":{"id":"1"}}"#,
            "\n",
            r#"{"type":"step_finish","part":{"cost":0.012,"tokens":{"input":120,"output":45,"cache":{"read":30,"write":10}}}}"#,
            "\n",
            r#"{"type":"step_finish","part":{"cost":0.008,"tokens":{"input":80,"output":15,"cache":{"read":5,"write":0}}}}"#,
            "\n",
        );
        let p = parse(Output::OpencodeJson, events);
        assert_eq!(p.tokens_in, Some(200));
        assert_eq!(p.tokens_out, Some(60));
        assert_eq!(p.tokens_cached, Some(45));
        assert!((p.cost.unwrap() - 0.020).abs() < 1e-9, "{p:?}");
        assert_eq!(p.error, None);
    }

    #[test]
    fn opencode_json_extracts_provider_quota_error_and_reset_hints() {
        let secret_piece_a = "tok";
        let secret_piece_b = "_test_99999";
        let secret = format!("{secret_piece_a}{secret_piece_b}");
        let ev_reset = format!(
            r#"{{"type":"error","error":{{"type":"provider.quota","data":{{"resets_at":"2099-01-01T00:00:00Z","message":"{secret}"}}}}}}"#
        );
        let p = parse(Output::OpencodeJson, &ev_reset);
        assert_eq!(p.error, Some(ErrorInfo::new(ErrorKind::QuotaExceeded)));
        assert_eq!(p.reset_at_epoch, Some(4_070_908_800));
        assert_eq!(p.retry_after_secs, None);
        let err_json = serde_json::to_string(&p.error).unwrap();
        assert!(!err_json.contains(&secret));

        let ev_retry = r#"{"type":"error","error":{"type":"provider.quota","message":"quota hit; retry after 120s"}}"#;
        let p2 = parse(Output::OpencodeJson, ev_retry);
        assert_eq!(p2.error, Some(ErrorInfo::new(ErrorKind::QuotaExceeded)));
        assert_eq!(p2.reset_at_epoch, None);
        assert_eq!(p2.retry_after_secs, Some(120));

        let ev_bare = r#"{"type":"error","error":{"type":"provider.quota"}}"#;
        let p3 = parse(Output::OpencodeJson, ev_bare);
        assert_eq!(p3.error, Some(ErrorInfo::new(ErrorKind::QuotaExceeded)));
        assert_eq!(p3.reset_at_epoch, None);
        assert_eq!(p3.retry_after_secs, None);
    }

    #[test]
    fn opencode_json_rejects_empty_and_truncated_json() {
        let p_empty = parse(Output::OpencodeJson, "");
        assert_eq!(p_empty.error, Some(ErrorInfo::unparsable(0)));

        let ws = "  \n";
        let p_ws = parse(Output::OpencodeJson, ws);
        assert_eq!(p_ws.error, Some(ErrorInfo::unparsable(ws.len())));

        let truncated = "{\"type\":\"step_start\"}\n{\"type\":\"error\",\"error\":";
        let p_trunc = parse(Output::OpencodeJson, truncated);
        assert_eq!(p_trunc.error, Some(ErrorInfo::unparsable(truncated.len())));

        let plain = parse(Output::OpencodeJson, "plain answer");
        assert_eq!(plain.response, "plain answer");
        assert_eq!(plain.error, None);
    }

    #[test]
    fn opencode_json_prefers_specific_error_over_earlier_generic() {
        let events = "{\"error\":\"oops\"}\n{\"error\":{\"code\":429}}\n";
        let p = parse(Output::OpencodeJson, events);
        assert_eq!(p.error, over_http(ErrorKind::RateLimit, 429));
    }

    #[test]
    fn opencode_json_sums_usage_and_avoids_double_counting() {
        let two = concat!(
            r#"{"usage":{"input_tokens":10,"output_tokens":5,"cache_read_tokens":2},"cost":0.01}"#,
            "\n",
            r#"{"usage":{"input_tokens":20,"output_tokens":7,"cache_read_input_tokens":3},"cost":0.02}"#,
            "\n",
        );
        let p = parse(Output::OpencodeJson, two);
        assert_eq!(
            (p.tokens_in, p.tokens_out, p.tokens_cached),
            (Some(30), Some(12), Some(5))
        );
        assert!((p.cost.unwrap() - 0.03).abs() < 1e-9, "{p:?}");

        let both = r#"{"usage":{"input_tokens":100,"output_tokens":10},"cost":0.05,"part":{"cost":0.05,"tokens":{"input":100,"output":10}}}"#;
        let p2 = parse(Output::OpencodeJson, both);
        assert_eq!((p2.tokens_in, p2.tokens_out), (Some(100), Some(10)));
        assert!((p2.cost.unwrap() - 0.05).abs() < 1e-9, "{p2:?}");
    }

    #[test]
    fn agy_json_non_string_status_is_error() {
        assert_eq!(
            parse(Output::AgyJson, r#"{"status":500}"#).error,
            over_http(ErrorKind::ProviderError, 500)
        );
        assert_eq!(
            parse(Output::AgyJson, r#"{"status":429}"#).error,
            over_http(ErrorKind::RateLimit, 429)
        );
        assert_eq!(
            parse(Output::AgyJson, r#"{"status":false}"#).error,
            Some(ErrorInfo::new(ErrorKind::HarnessError))
        );
        assert_eq!(
            parse(Output::AgyJson, r#"{"status":null}"#).error,
            Some(ErrorInfo::new(ErrorKind::HarnessError))
        );
    }

    /// What the last line of a failed run says, as the journal keeps it.
    fn kept(format: Output, stdout: &str) -> (String, Option<u16>) {
        let out = Outcome {
            code: Some(1),
            stdout: stdout.to_owned(),
            stderr: String::new(),
            timed_out: false,
            seconds: 1.0,
        };
        let error = classify_outcome(&out, parse(format, stdout).error).unwrap();
        (error.kind.as_str().to_owned(), error.http_status)
    }

    /// The lines are those of Claude Code 2.1.354 in front of a server that fails, shortened.
    #[test]
    fn a_failure_of_the_provider_is_told_from_one_of_the_harness() {
        let line = |status: &str, words: &str| {
            format!(
                r#"{{"type":"result","subtype":"success","is_error":true,"api_error_status":{status},"result":"{words}","terminal_reason":"api_error"}}"#
            )
        };
        for (status, words, kind) in [
            (
                "503",
                "API Error: 503 no. This is a server-side issue",
                "provider_error",
            ),
            (
                "404",
                "There's an issue with the selected model (m).",
                "provider_error",
            ),
            (
                "529",
                "API Error: 529 no. This is a server-side issue",
                "rate_limit",
            ),
            (
                "400",
                "API Error: 400 your quota is used up",
                "quota_exceeded",
            ),
            (
                "null",
                "API Error: Connection refused (ECONNREFUSED)",
                "network_error",
            ),
            ("null", "API Error: something new", "provider_error"),
        ] {
            let status_kept = status.parse().ok();
            assert_eq!(
                kept(Output::ClaudeJson, &line(status, words)),
                (kind.to_owned(), status_kept),
                "{status} {words}"
            );
        }
        // It gave up by itself: nobody else is to blame.
        let turns = r#"{"type":"result","subtype":"error_max_turns","is_error":true}"#;
        assert_eq!(kept(Output::ClaudeJson, turns).0, "non_zero_exit");
        let opencode = r#"{"type":"error","error":{"name":"APIError","data":{"message":"no","statusCode":502}}}"#;
        let (kind, status) = kept(Output::OpencodeJson, opencode);
        assert_eq!((kind.as_str(), status), ("provider_error", Some(502)));
    }

    /// `caig ask` names the kind itself, in the words of [`ErrorKind`].
    #[test]
    fn the_reason_caig_gives_is_kept() {
        let line = |kind: &str, code: &str, words: &str| {
            format!(
                r#"{{"type":"result","subtype":"error","is_error":true,"result":"","error":{{"type":"{kind}","code":{code},"message":"{words}"}}}}"#
            )
        };
        for (kind, code, words, want) in [
            (
                "cut_off",
                "null",
                "the answer was cut off before its end",
                "cut_off",
            ),
            (
                "refused",
                "null",
                "a filter of the provider refused it",
                "refused",
            ),
            ("empty", "null", "the answer came without a word", "empty"),
            ("unsupported", "null", "not sent", "unsupported"),
            (
                "rate_limit",
                "429",
                "too many requests for now",
                "rate_limit",
            ),
            (
                "harness_error",
                "502",
                "the provider failed",
                "provider_error",
            ),
            (
                "provider_error",
                "null",
                "the provider failed",
                "provider_error",
            ),
        ] {
            let got = kept(Output::ClaudeJson, &line(kind, code, words));
            assert_eq!(got, (want.to_owned(), code.parse().ok()), "{kind}");
        }
    }

    #[test]
    fn claude_json_error_subtype_is_error_even_when_is_error_false() {
        let j = r#"{"type":"result","subtype":"error_max_turns","is_error":false,"usage":{"input_tokens":10}}"#;
        assert_eq!(
            parse(Output::ClaudeJson, j).error,
            Some(ErrorInfo::new(ErrorKind::HarnessError))
        );
        let ok = r#"{"type":"result","subtype":"success","is_error":false,"result":"ok"}"#;
        assert_eq!(parse(Output::ClaudeJson, ok).error, None);
    }

    #[test]
    fn extract_reset_hint_parses_milliseconds_and_explicit_units() {
        assert_eq!(
            extract_reset_hint_from_text("rate limit exceeded; retry after 500 milliseconds"),
            (None, Some(1))
        );
        assert_eq!(
            extract_reset_hint_from_text("retry after 1500 millisecond"),
            (None, Some(2))
        );
        assert_eq!(
            extract_reset_hint_from_text("retry after 250ms"),
            (None, Some(1))
        );
        assert_eq!(
            extract_reset_hint_from_text("retry after 3 minutes"),
            (None, Some(180))
        );
        assert_eq!(
            extract_reset_hint_from_text("retry after 2 hours"),
            (None, Some(7200))
        );
        assert_eq!(
            extract_reset_hint_from_text("retry after 10 more"),
            (None, Some(10))
        );
    }
}
