//! Structured error classification: fixed enum kinds plus optional numbers (exit code, unparsable
//! byte length, HTTP status, retry delay). Never carries free text from a harness, observer, or
//! model.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::proc::Outcome;

/// Closed set of error categories recorded in JSONL logs, observation caches, and stdout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    StartFailed,
    TimedOut,
    NonZeroExit,
    KilledBySignal,
    RateLimit,
    PaymentRequired,
    QuotaExceeded,
    AuthError,
    NetworkError,
    HarnessError,
    Unparsable,
    GateFailed,
    GateTimedOut,
    GateStartFailed,
    ObserverMissingBinary,
    ObserverMisconfigured,
    ObserverTaskFailed,
    ObserverProviderMissing,
    ObserverGroupMissing,
    ObserverProviderError,
    ObserverRefreshFailed,
    /// We refused to send it: the provider never saw it, so it is no failure of theirs.
    Unsupported,
}

impl ErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorKind::StartFailed => "start_failed",
            ErrorKind::TimedOut => "timed_out",
            ErrorKind::NonZeroExit => "non_zero_exit",
            ErrorKind::KilledBySignal => "killed_by_signal",
            ErrorKind::RateLimit => "rate_limit",
            ErrorKind::PaymentRequired => "payment_required",
            ErrorKind::QuotaExceeded => "quota_exceeded",
            ErrorKind::AuthError => "auth_error",
            ErrorKind::NetworkError => "network_error",
            ErrorKind::HarnessError => "harness_error",
            ErrorKind::Unparsable => "unparsable",
            ErrorKind::GateFailed => "gate_failed",
            ErrorKind::GateTimedOut => "gate_timed_out",
            ErrorKind::GateStartFailed => "gate_start_failed",
            ErrorKind::ObserverMissingBinary => "observer_missing_binary",
            ErrorKind::ObserverMisconfigured => "observer_misconfigured",
            ErrorKind::ObserverTaskFailed => "observer_task_failed",
            ErrorKind::ObserverProviderMissing => "observer_provider_missing",
            ErrorKind::ObserverGroupMissing => "observer_group_missing",
            ErrorKind::ObserverProviderError => "observer_provider_error",
            ErrorKind::ObserverRefreshFailed => "observer_refresh_failed",
            ErrorKind::Unsupported => "unsupported",
        }
    }

    pub fn is_specific(self) -> bool {
        matches!(
            self,
            ErrorKind::RateLimit
                | ErrorKind::PaymentRequired
                | ErrorKind::QuotaExceeded
                | ErrorKind::AuthError
                | ErrorKind::NetworkError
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

/// Structured error record: enum kind plus optional numbers. Contains no string fields by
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
        429 => Some(ErrorKind::RateLimit),
        402 => Some(ErrorKind::PaymentRequired),
        401 | 403 => Some(ErrorKind::AuthError),
        _ => None,
    }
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
    } else if lower.contains("429")
        || lower.contains("rate limit")
        || lower.contains("rate_limit")
        || lower.contains("too many requests")
        || lower.contains("overloaded")
    {
        Some(ErrorKind::RateLimit)
    } else if lower.contains("402")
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
        || lower.contains("refused")
    {
        Some(ErrorKind::QuotaExceeded)
    } else if lower.contains("401")
        || lower.contains("403")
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
    Some(ErrorInfo {
        http_status: parsed_error.and_then(|pe| pe.http_status),
        retry_after_secs: parsed_error.and_then(|pe| pe.retry_after_secs),
        ..exit_err
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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

        let ours = ErrorInfo::new(ErrorKind::Unsupported);
        assert_eq!(
            serde_json::to_string(&ours).unwrap(),
            r#"{"kind":"unsupported"}"#
        );
        assert_eq!(ours.kind.as_str(), "unsupported");
        assert!(!ours.kind.is_exhaustion() && !ours.kind.is_specific());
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
}
