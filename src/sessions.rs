//! Session registry: validated lifecycle records over harness cards, kept in an append-only
//! JSON-lines journal.
//!
//! A session records WHICH declared launch was used and how far it got. It is data only: this
//! module never starts, attaches to, or stops a process. Every harness and launch named by a
//! session must exist on a loaded card, so the registry validates against the same cards the
//! rest of the crate uses.
//!
//! The journal is one JSON object per line, written and read through `cfrgl::journal` as
//! state: writers hold `<journal>.lock` from the check of the last state until the line is on
//! the disk, readers share it, an append that fails leaves the journal as it was, and a last
//! line a writer never finished is ignored by readers and moved to `<journal>.torn` by the next
//! writer, both saying so on standard error. A damaged whole line is an error here: what a
//! session may do next depends on every record before it.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use cfrgl::journal::{Journal, Warning};
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};

use crate::cards::{HarnessCard, load_cards};
use crate::harness::{format_rfc3339_utc, is_rfc3339_utc};

/// Longest accepted free-text note, in characters.
pub const NOTE_MAX_CHARS: usize = 120;

/// Current wall-clock time as an RFC 3339 UTC timestamp, from the system clock
/// (`SystemTime::now`, whole seconds, no sub-second part). Not injectable: tests never depend
/// on it.
pub fn now_rfc3339() -> Result<String> {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before the Unix epoch")?
        .as_secs();
    Ok(format_rfc3339_utc(secs))
}

/// Lifecycle state of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionState {
    /// Recorded, not started yet.
    Declared,
    /// The harness was launched.
    Running,
    /// The harness exited successfully.
    Finished,
    /// The harness exited with an error.
    Failed,
    /// The harness hit its timeout.
    TimedOut,
    /// The run was interrupted (signal or operator).
    Interrupted,
}

impl SessionState {
    /// Whether `self -> next` is a legal transition.
    ///
    /// `Declared -> Running | Finished | Failed`;
    /// `Running -> Finished | Failed | TimedOut | Interrupted`;
    /// terminal states (`Finished`, `Failed`, `TimedOut`, `Interrupted`) accept nothing.
    pub fn can_transition_to(self, next: SessionState) -> bool {
        use SessionState::*;
        matches!(
            (self, next),
            (Declared, Running | Finished | Failed)
                | (Running, Finished | Failed | TimedOut | Interrupted)
        )
    }

    /// Whether no further transition is legal from this state.
    pub fn is_terminal(self) -> bool {
        !matches!(self, SessionState::Declared | SessionState::Running)
    }

    /// Stable kebab-case name (as serialized).
    pub fn as_str(self) -> &'static str {
        match self {
            SessionState::Declared => "declared",
            SessionState::Running => "running",
            SessionState::Finished => "finished",
            SessionState::Failed => "failed",
            SessionState::TimedOut => "timed-out",
            SessionState::Interrupted => "interrupted",
        }
    }

    /// Parse a kebab-case state name.
    pub fn parse(s: &str) -> Option<SessionState> {
        match s {
            "declared" => Some(SessionState::Declared),
            "running" => Some(SessionState::Running),
            "finished" => Some(SessionState::Finished),
            "failed" => Some(SessionState::Failed),
            "timed-out" => Some(SessionState::TimedOut),
            "interrupted" => Some(SessionState::Interrupted),
            _ => None,
        }
    }
}

/// One session record. There is no path, host, key or secret field, by construction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub id: String,
    /// Harness card name (must be loaded).
    pub harness: String,
    /// Launch id on that card (must exist).
    pub launch_id: String,
    pub state: SessionState,
    /// RFC 3339 UTC timestamp of the first record for this id.
    pub created_at: String,
    /// RFC 3339 UTC timestamp of this record.
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Session {
    /// A new `Declared` session with `created_at == updated_at == at`.
    #[allow(clippy::too_many_arguments)]
    pub fn declared(
        id: String,
        harness: String,
        launch_id: String,
        at: String,
        order_id: Option<String>,
        note: Option<String>,
    ) -> Session {
        Session {
            id,
            harness,
            launch_id,
            state: SessionState::Declared,
            created_at: at.clone(),
            updated_at: at,
            order_id,
            note,
        }
    }
}

/// Validate a note: at most [`NOTE_MAX_CHARS`] characters and no control characters.
pub fn validate_note(note: &str) -> Result<()> {
    if note.chars().count() > NOTE_MAX_CHARS {
        bail!(
            "note is {} characters (max {})",
            note.chars().count(),
            NOTE_MAX_CHARS
        );
    }
    if note.chars().any(char::is_control) {
        bail!("note contains a control character");
    }
    Ok(())
}

fn find_card<'a>(cards: &'a [HarnessCard], harness: &str) -> Option<&'a HarnessCard> {
    cards.iter().find(|c| c.harness == harness)
}

/// Validate a session's identity and invariant fields against `cards` (harness card exists,
/// launch exists on it, timestamps are RFC 3339 UTC, note is well-formed) and against
/// `last_state` for the same id (only a legal transition is accepted).
fn validate(cards: &[HarnessCard], last_state: Option<SessionState>, s: &Session) -> Result<()> {
    if s.id.trim().is_empty() {
        bail!("session id must not be empty");
    }
    if s.id.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("session id must not contain whitespace or control characters");
    }
    let Some(card) = find_card(cards, &s.harness) else {
        bail!("unknown harness {:?}", s.harness);
    };
    if card.launches.is_empty() {
        bail!("harness {:?} declares no launches", s.harness);
    }
    if !card.launches.iter().any(|l| l.id == s.launch_id) {
        bail!(
            "unknown launch {:?} on harness {:?}",
            s.launch_id,
            s.harness
        );
    }
    for (name, val) in [("created_at", &s.created_at), ("updated_at", &s.updated_at)] {
        if !is_rfc3339_utc(val) {
            bail!("{name} is not an RFC 3339 UTC timestamp: {val:?}");
        }
    }
    if let Some(note) = &s.note {
        validate_note(note).with_context(|| format!("session {:?}", s.id))?;
    }
    match last_state {
        None if s.state != SessionState::Declared => {
            bail!(
                "new session {:?} must start in state declared, not {}",
                s.id,
                s.state.as_str()
            );
        }
        Some(prev) if !prev.can_transition_to(s.state) => {
            bail!(
                "illegal transition {} -> {} for session {:?}",
                prev.as_str(),
                s.state.as_str(),
                s.id
            );
        }
        _ => {}
    }
    Ok(())
}

/// One journal line as a record.
fn parse_record(line: &[u8]) -> serde_json::Result<Session> {
    serde_json::from_slice(line)
}

/// Print the journal's warnings, but not the one for a damaged line: that is an error here.
fn warn(warning: &Warning<'_>) {
    if !matches!(warning, Warning::Damaged { .. }) {
        eprintln!("warning: {warning}");
    }
}

/// The journal at `path`, as state.
fn journal(path: &Path) -> Journal {
    Journal::state(path).on_warning(warn)
}

/// Create the directory a journal lives in.
fn create_parent(journal: &Path) -> Result<()> {
    if let Some(parent) = journal.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    Ok(())
}

/// Append `line`, one JSON value, as a line of its own to the JSON-lines file at `path`, the way
/// the session journal is written: under the exclusive lock on `<path>.lock`, an unfinished last
/// line moved to `<path>.torn` first, fsynced, and the file left as it was when that fails. The
/// file and its directory are created when missing. What the line says is not checked.
pub fn append_record(path: &Path, line: &str) -> Result<()> {
    if line.contains('\n') || serde_json::from_str::<IgnoredAny>(line).is_err() {
        bail!("a record is one JSON value on one line");
    }
    journal(path).append(line)?;
    Ok(())
}

/// Append-only registry backed by a JSON-lines journal file.
#[derive(Debug, Clone)]
pub struct SessionRegistry {
    path: PathBuf,
    cards: Vec<HarnessCard>,
}

impl SessionRegistry {
    /// Open (or create) the registry at `path`, validating against the cards in `cards_dir`.
    /// Creates the parent directory; a missing journal file is an empty registry.
    pub fn open(path: impl AsRef<Path>, cards_dir: &Path) -> Result<SessionRegistry> {
        let path = path.as_ref().to_path_buf();
        create_parent(&path)?;
        let cards = load_cards(cards_dir)?;
        let reg = SessionRegistry { path, cards };
        // Parse eagerly so a corrupt journal fails here, not later. What to say about an
        // unfinished line is left to the call that reads or writes next.
        journal(&reg.path)
            .on_warning(|_| {})
            .read(parse_record)?
            .strict()?;
        Ok(reg)
    }

    /// Journal file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Every record in file order (one per appended line).
    pub fn records(&self) -> Result<Vec<Session>> {
        Ok(journal(&self.path).read(parse_record)?.strict()?)
    }

    /// Latest state per id, in first-appearance (file) order.
    pub fn list(&self) -> Result<Vec<Session>> {
        let mut latest: Vec<Session> = Vec::new();
        let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for record in self.records()? {
            match index.get(&record.id) {
                Some(&i) => latest[i] = record,
                None => {
                    index.insert(record.id.clone(), latest.len());
                    latest.push(record);
                }
            }
        }
        Ok(latest)
    }

    /// Latest record for `id`, if any.
    pub fn by_id(&self, id: &str) -> Result<Option<Session>> {
        Ok(self.list()?.into_iter().find(|s| s.id == id))
    }

    /// Validate `session` against the cards and the last recorded state for its id, then
    /// append it as one JSON line and fsync, all under the journal lock. Nothing is written
    /// when validation fails.
    pub fn append(&self, session: &Session) -> Result<()> {
        let journal = journal(&self.path);
        let mut turn = journal.lock()?;
        let records = turn.read(parse_record)?.strict()?;
        let last = records.into_iter().rfind(|r| r.id == session.id);
        if let Some(prev) = &last {
            if prev.harness != session.harness || prev.launch_id != session.launch_id {
                bail!(
                    "session {:?} was declared on {}:{} and cannot move to {}:{}",
                    session.id,
                    prev.harness,
                    prev.launch_id,
                    session.harness,
                    session.launch_id
                );
            }
            if prev.created_at != session.created_at {
                bail!("session {:?}: created_at must not change", session.id);
            }
        }
        // The journal's schema wants a non-empty order id. An older record that has an empty
        // one may still change state.
        if session
            .order_id
            .as_deref()
            .is_some_and(|o| o.trim().is_empty())
            && last.as_ref().is_none_or(|p| p.order_id != session.order_id)
        {
            bail!("session {:?}: order_id must not be empty", session.id);
        }
        validate(&self.cards, last.map(|p| p.state), session)?;
        let line = serde_json::to_string(session).context("serialize session")?;
        turn.append(line)?;
        Ok(())
    }
}
