//! Structured error classification: fixed enum kinds plus optional numbers (exit code, unparsable
//! byte length, HTTP status, retry delay). Never carries free text from a harness, observer, or
//! model; the only name kept from a record is that of a kind added later ([`KindName`]).

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::proc::Outcome;

/// Longest kind name a record keeps when this version does not know it.
const KIND_NAME_MAX: usize = 48;

/// The name of an error kind this version does not know, kept so that a record is written back
/// as it was read. It holds lower-case letters, digits and `_` only, so no free text: anything
/// else is dropped and the name is empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindName {
    bytes: [u8; KIND_NAME_MAX],
    len: u8,
}

impl KindName {
    fn new(text: &str) -> Self {
        let mut bytes = [0; KIND_NAME_MAX];
        let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
        let len = if text.len() <= KIND_NAME_MAX && text.bytes().all(plain) {
            bytes[..text.len()].copy_from_slice(text.as_bytes());
            text.len() as u8
        } else {
            0
        };
        Self { bytes, len }
    }

    /// The name as read; empty when it was not a plain name.
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

macro_rules! error_kinds {
    ($($(#[$doc:meta])* $variant:ident => $name:literal,)*) => {
        /// Error categories recorded in JSONL logs, observation caches, and stdout. A record
        /// with a kind added later is read as [`ErrorKind::Other`], not refused.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum ErrorKind {
            $($(#[$doc])* $variant,)*
            /// A kind this version does not know.
            Other(KindName),
        }

        impl ErrorKind {
            /// The name of the kind; `other` for one this version does not know.
            pub fn as_str(self) -> &'static str {
                match self {
                    $(ErrorKind::$variant => $name,)*
                    ErrorKind::Other(_) => "other",
                }
            }

            fn from_name(text: &str) -> Self {
                match text {
                    $($name => ErrorKind::$variant,)*
                    "other" => ErrorKind::Other(KindName::new("")),
                    unknown => ErrorKind::Other(KindName::new(unknown)),
                }
            }
        }
    };
}

error_kinds! {
    StartFailed => "start_failed",
    TimedOut => "timed_out",
    NonZeroExit => "non_zero_exit",
    KilledBySignal => "killed_by_signal",
    RateLimit => "rate_limit",
    PaymentRequired => "payment_required",
    QuotaExceeded => "quota_exceeded",
    AuthError => "auth_error",
    NetworkError => "network_error",
    HarnessError => "harness_error",
    /// The provider failed or turned the request down, and nothing closer is known: no model has
    /// worked on it, so it says nothing about one.
    ProviderError => "provider_error",
    /// The answer reached a limit of length and stops in the middle.
    CutOff => "cut_off",
    /// A filter of the provider refused the question or the answer.
    Refused => "refused",
    /// An answer without a word.
    Empty => "empty",
    Unparsable => "unparsable",
    GateFailed => "gate_failed",
    GateTimedOut => "gate_timed_out",
    GateStartFailed => "gate_start_failed",
    ObserverMissingBinary => "observer_missing_binary",
    ObserverMisconfigured => "observer_misconfigured",
    ObserverTaskFailed => "observer_task_failed",
    ObserverProviderMissing => "observer_provider_missing",
    ObserverGroupMissing => "observer_group_missing",
    ObserverProviderError => "observer_provider_error",
    ObserverRefreshFailed => "observer_refresh_failed",
    /// We refused to send it: the provider never saw it, so it is no failure of theirs.
    Unsupported => "unsupported",
}

/// A kind read but not known is written as read.
impl Serialize for ErrorKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match self {
            ErrorKind::Other(name) if !name.as_str().is_empty() => name.as_str(),
            kind => kind.as_str(),
        })
    }
}

impl<'de> Deserialize<'de> for ErrorKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|text| Self::from_name(&text))
    }
}

impl ErrorKind {
    /// True when the kind names the cause. [`ErrorKind::ProviderError`] does not: a closer one
    /// found elsewhere in the output replaces it.
    pub fn is_specific(self) -> bool {
        matches!(
            self,
            ErrorKind::RateLimit
                | ErrorKind::PaymentRequired
                | ErrorKind::QuotaExceeded
                | ErrorKind::AuthError
                | ErrorKind::NetworkError
                | ErrorKind::CutOff
                | ErrorKind::Refused
                | ErrorKind::Empty
        )
    }

    /// True when the source reported that this offer is exhausted or rate-limited right now.
    pub fn is_exhaustion(self) -> bool {
        matches!(
            self,
            ErrorKind::QuotaExceeded | ErrorKind::RateLimit | ErrorKind::PaymentRequired
        )
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a launcher records when it starts nothing because a server's variable is missing: our own
/// refusal. The variable's name is in the [`MissingEnv`](crate::MissingEnv) it prints.
impl From<&crate::MissingEnv> for ErrorInfo {
    fn from(_: &crate::MissingEnv) -> Self {
        Self::new(ErrorKind::Unsupported)
    }
}

/// Structured error record: enum kind plus optional numbers. Contains no free text by
/// construction. Every field beside `kind` may be absent, so older records stay readable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorInfo {
    pub kind: ErrorKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<usize>,
    /// HTTP status of the answer, where there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    /// Seconds to wait before trying again, where that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<u64>,
}

impl ErrorInfo {
    pub const fn new(kind: ErrorKind) -> Self {
        Self {
            kind,
            exit_code: None,
            length: None,
            http_status: None,
            retry_after_secs: None,
        }
    }

    pub const fn with_exit_code(kind: ErrorKind, exit_code: Option<i32>) -> Self {
        Self {
            kind,
            exit_code,
            length: None,
            http_status: None,
            retry_after_secs: None,
        }
    }

    pub const fn unparsable(length: usize) -> Self {
        Self {
            kind: ErrorKind::Unparsable,
            exit_code: None,
            length: Some(length),
            http_status: None,
            retry_after_secs: None,
        }
    }
}

impl fmt::Display for ErrorInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind.as_str())?;
        if let Some(code) = self.exit_code {
            write!(f, " (exit {code})")?;
        }
        if let Some(len) = self.length {
            write!(f, " (len={len})")?;
        }
        if let Some(status) = self.http_status {
            write!(f, " (http {status})")?;
        }
        if let Some(secs) = self.retry_after_secs {
            write!(f, " (retry after {secs}s)")?;
        }
        Ok(())
    }
}

/// Map a numeric status/error code to a specific `ErrorKind` when recognized.
pub fn classify_http_code(code: u64) -> Option<ErrorKind> {
    match code {
        // 529 is how Anthropic says "overloaded".
        429 | 529 => Some(ErrorKind::RateLimit),
        402 => Some(ErrorKind::PaymentRequired),
        401 | 403 => Some(ErrorKind::AuthError),
        _ => None,
    }
}

fn contains_code(haystack: &str, code: &str) -> bool {
    let bytes = haystack.as_bytes();
    haystack.match_indices(code).any(|(pos, _)| {
        let before = pos == 0 || !bytes[pos - 1].is_ascii_digit();
        let after = pos + code.len() == bytes.len() || !bytes[pos + code.len()].is_ascii_digit();
        before && after
    })
}

/// Inspect raw text ONLY to classify it into a fixed `ErrorKind`. Never returns any slice of
/// `text`.
pub fn classify_text_kind(text: &str) -> Option<ErrorKind> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("connection refused")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("dns")
        || lower.contains("network")
    {
        Some(ErrorKind::NetworkError)
    } else if contains_code(&lower, "429")
        || lower.contains("rate limit")
        || lower.contains("rate_limit")
        || lower.contains("too many requests")
        || lower.contains("overloaded")
    {
        Some(ErrorKind::RateLimit)
    } else if contains_code(&lower, "402")
        || lower.contains("payment required")
        || lower.contains("insufficient balance")
        || lower.contains("no balance")
    {
        Some(ErrorKind::PaymentRequired)
    } else if lower.contains("provider.quota")
        || lower.contains("quota")
        || lower.contains("usage limit")
        || lower.contains("limit reached")
        || lower.contains("resource_exhausted")
        || lower.contains("insufficient_quota")
        || lower.contains("out of credits")
        || lower.contains("credit limit")
        || lower.contains("daily limit")
        || lower.contains("weekly limit")
        || lower.contains("5-hour limit")
        || lower.contains("five-hour limit")
        || lower.contains("exhausted")
    {
        Some(ErrorKind::QuotaExceeded)
    } else if contains_code(&lower, "401")
        || contains_code(&lower, "403")
        || lower.contains("unauthorized")
        || lower.contains("forbidden")
        || lower.contains("invalid api key")
        || lower.contains("authentication")
    {
        Some(ErrorKind::AuthError)
    } else {
        None
    }
}

/// Classify a non-zero exit (or signal kill) + stderr into a fixed `ErrorInfo`.
pub fn classify_exit(code: Option<i32>, stderr: &str) -> ErrorInfo {
    if let Some(kind) = classify_text_kind(stderr) {
        return ErrorInfo::with_exit_code(kind, code);
    }
    match code {
        Some(c) => ErrorInfo::with_exit_code(ErrorKind::NonZeroExit, Some(c)),
        None => ErrorInfo::new(ErrorKind::KilledBySignal),
    }
}

/// Combine subprocess outcome and parsed harness error into a single structured `ErrorInfo`.
///
/// Our own refusal (`Unsupported`) stands whatever the process printed. The parsed error's
/// numbers are kept, with the process's exit code, where the kind is the parsed one or one that
/// says nothing about the cause.
pub fn classify_outcome(out: &Outcome, parsed_error: Option<ErrorInfo>) -> Option<ErrorInfo> {
    if out.timed_out {
        return Some(ErrorInfo::new(ErrorKind::TimedOut));
    }
    if out.code == Some(0) {
        return parsed_error;
    }
    let exited = |pe: ErrorInfo| ErrorInfo {
        exit_code: out.code,
        ..pe
    };
    if let Some(pe) = parsed_error
        && pe.kind == ErrorKind::Unsupported
    {
        return Some(exited(pe));
    }
    // A kind read from the process's output, with the parsed numbers if it is the parsed kind.
    let of_kind = |kind| match parsed_error {
        Some(pe) if pe.kind == kind => exited(pe),
        _ => ErrorInfo::with_exit_code(kind, out.code),
    };
    let exit_err = classify_exit(out.code, &out.stderr);
    if exit_err.kind.is_specific() {
        return Some(of_kind(exit_err.kind));
    }
    if let Some(pe) = parsed_error
        && pe.kind.is_specific()
    {
        return Some(exited(pe));
    }
    if let Some(stdout_kind) = classify_text_kind(&out.stdout) {
        return Some(of_kind(stdout_kind));
    }
    // Nothing closer was found. That the provider failed still says more than an exit code.
    match parsed_error {
        Some(pe) if pe.kind == ErrorKind::ProviderError => Some(exited(pe)),
        _ => Some(ErrorInfo {
            http_status: parsed_error.and_then(|pe| pe.http_status),
            retry_after_secs: parsed_error.and_then(|pe| pe.retry_after_secs),
            ..exit_err
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_added_later_is_kept_and_does_not_refuse_the_record() {
        let text = r#"{"kind":"moved_away","http_status":410}"#;
        let got: ErrorInfo = serde_json::from_str(text).unwrap();
        assert!(matches!(got.kind, ErrorKind::Other(name) if name.as_str() == "moved_away"));
        assert_eq!((got.kind.as_str(), got.http_status), ("other", Some(410)));
        assert!(!got.kind.is_exhaustion() && !got.kind.is_specific());
        assert_eq!(serde_json::to_string(&got).unwrap(), text);
        for free in ["Bearer abc", &"a".repeat(49)] {
            let got: ErrorKind = serde_json::from_value(free.into()).unwrap();
            assert_eq!(serde_json::to_string(&got).unwrap(), r#""other""#);
        }
    }

    #[test]
    fn our_refusal_is_written_and_read_under_its_name() {
        let refusal = ErrorInfo::new(ErrorKind::Unsupported);
        let written = serde_json::to_string(&refusal).unwrap();
        assert_eq!(written, r#"{"kind":"unsupported"}"#);
        assert_eq!(refusal.to_string(), "unsupported");
        let read: ErrorKind = serde_json::from_str(r#""unsupported""#).unwrap();
        assert_eq!(read, ErrorKind::Unsupported);
        assert!(!read.is_exhaustion() && !read.is_specific());
    }

    #[test]
    fn classify_exit_produces_only_enum_kind_and_exit_code() {
        let e1 = classify_exit(
            Some(1),
            "HTTP 429 Authorization: Basic dXNlcjpwYXNz customtok_9999999",
        );
        assert_eq!(e1, ErrorInfo::with_exit_code(ErrorKind::RateLimit, Some(1)));
        let serialized = serde_json::to_string(&e1).unwrap();
        assert!(!serialized.contains("dXNlcjpwYXNz"));
        assert!(!serialized.contains("customtok"));

        let e2 = classify_exit(Some(2), "echoed brief SECRET_BRIEF_123 Basic dXNlcjpwYXNz");
        assert_eq!(
            e2,
            ErrorInfo::with_exit_code(ErrorKind::NonZeroExit, Some(2))
        );
        assert_eq!(e2.to_string(), "non_zero_exit (exit 2)");

        let e3 = classify_exit(None, "secret payload");
        assert_eq!(e3, ErrorInfo::new(ErrorKind::KilledBySignal));
    }

    #[test]
    fn unparsable_carries_length_only() {
        let e = ErrorInfo::unparsable(42);
        assert_eq!(
            serde_json::to_value(e).unwrap(),
            serde_json::json!({"kind": "unparsable", "length": 42})
        );
        assert_eq!(e.to_string(), "unparsable (len=42)");
    }

    #[test]
    fn a_refusal_of_ours_and_the_wait_are_recorded_and_old_records_still_read() {
        let old: ErrorInfo =
            serde_json::from_str(r#"{"kind":"rate_limit","exit_code":1}"#).unwrap();
        assert_eq!(
            old,
            ErrorInfo::with_exit_code(ErrorKind::RateLimit, Some(1))
        );
        assert_eq!(
            serde_json::to_string(&old).unwrap(),
            r#"{"kind":"rate_limit","exit_code":1}"#
        );

        let mut new = ErrorInfo::new(ErrorKind::RateLimit);
        new.http_status = Some(429);
        new.retry_after_secs = Some(30);
        let line = serde_json::to_string(&new).unwrap();
        assert_eq!(
            line,
            r#"{"kind":"rate_limit","http_status":429,"retry_after_secs":30}"#
        );
        assert_eq!(serde_json::from_str::<ErrorInfo>(&line).unwrap(), new);
        assert_eq!(new.to_string(), "rate_limit (http 429) (retry after 30s)");
    }

    fn failed(stdout: &str, stderr: &str) -> Outcome {
        Outcome {
            code: Some(1),
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
            timed_out: false,
            seconds: 0.0,
        }
    }

    #[test]
    fn a_failed_process_does_not_turn_our_refusal_into_its_failure() {
        let ours = ErrorInfo::new(ErrorKind::Unsupported);
        let recorded = ErrorInfo::with_exit_code(ErrorKind::Unsupported, Some(1));
        assert_eq!(
            classify_outcome(&failed("", ""), Some(ours)),
            Some(recorded)
        );
    }

    #[test]
    fn our_refusal_does_not_block_the_offer_because_of_a_word_in_the_output() {
        let ours = ErrorInfo::new(ErrorKind::Unsupported);
        for out in [failed("", "request refused"), failed("429", "")] {
            let got = classify_outcome(&out, Some(ours)).unwrap();
            assert_eq!(got.kind, ErrorKind::Unsupported);
            assert!(!got.kind.is_exhaustion());
        }
    }

    #[test]
    fn a_failed_process_keeps_the_parsed_numbers() {
        let mut limit = ErrorInfo::new(ErrorKind::RateLimit);
        limit.http_status = Some(429);
        limit.retry_after_secs = Some(30);
        let mut kept = limit;
        kept.exit_code = Some(1);
        // Alone, with the same kind on stderr, and with it on stdout.
        for out in [
            failed("", ""),
            failed("", "429 too many"),
            failed("429", ""),
        ] {
            assert_eq!(classify_outcome(&out, Some(limit)), Some(kept));
        }
        // Another cause on stderr says nothing about these numbers.
        assert_eq!(
            classify_outcome(&failed("", "401"), Some(limit)),
            Some(ErrorInfo::with_exit_code(ErrorKind::AuthError, Some(1)))
        );
        // A parsed error that names no cause leaves the exit code, and its numbers with it.
        let mut vague = ErrorInfo::new(ErrorKind::HarnessError);
        vague.http_status = Some(500);
        let got = classify_outcome(&failed("", ""), Some(vague)).unwrap();
        assert_eq!(
            (got.kind, got.exit_code, got.http_status),
            (ErrorKind::NonZeroExit, Some(1), Some(500))
        );
    }

    #[test]
    fn classifies_connection_refused_as_network_and_quota_refusal_as_exhaustion() {
        assert_eq!(
            classify_text_kind("connection refused by peer"),
            Some(ErrorKind::NetworkError)
        );
        assert_eq!(
            classify_text_kind("provider.quota exceeded"),
            Some(ErrorKind::QuotaExceeded)
        );
        assert_eq!(
            classify_text_kind("launcher refused: daily limit reached"),
            Some(ErrorKind::QuotaExceeded)
        );
        assert!(ErrorKind::QuotaExceeded.is_exhaustion());
        assert!(ErrorKind::RateLimit.is_exhaustion());
        assert!(ErrorKind::PaymentRequired.is_exhaustion());
        assert!(!ErrorKind::NetworkError.is_exhaustion());
    }

    #[test]
    fn digits_inside_larger_numbers_and_bare_refused_are_not_exhaustion() {
        assert_eq!(classify_text_kind(r#"{"duration_ms": 14290}"#), None);
        assert_eq!(classify_text_kind("count 40200"), None);
        assert_eq!(classify_text_kind("exit 1401"), None);
        assert_eq!(classify_text_kind("code 2403"), None);
        assert_eq!(classify_text_kind("permission refused"), None);

        assert_eq!(classify_text_kind("HTTP 429"), Some(ErrorKind::RateLimit));
        assert_eq!(
            classify_text_kind("status=402"),
            Some(ErrorKind::PaymentRequired)
        );
        assert_eq!(classify_text_kind("401"), Some(ErrorKind::AuthError));
        assert_eq!(classify_text_kind("403"), Some(ErrorKind::AuthError));
    }
}
