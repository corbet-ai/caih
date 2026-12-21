//! Session registry: validated lifecycle records over harness cards, kept in an append-only
//! JSON-lines journal.
//!
//! A session records WHICH declared launch was used and how far it got. It is data only: this
//! module never starts, attaches to, or stops a process. Every harness and launch named by a
//! session must exist on a loaded card, so the registry validates against the same cards the
//! rest of the crate uses.
//!
//! The journal is one JSON object per line, appended and fsynced. Writers hold an exclusive
//! lock on `<journal>.lock` from the check of the last state to the fsync, so concurrent
//! writers are serialized; readers hold it shared.
//!
//! A last line without a newline that is not a whole JSON value was never acknowledged (the
//! writer died mid-line, or has not finished). Readers ignore it, the next writer moves it to
//! `<journal>.torn`, and both say so on standard error. A broken line that ends in a newline
//! is an error. An append that fails leaves the journal as it was.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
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
    if let Some(prev) = last_state
        && !prev.can_transition_to(s.state)
    {
        bail!(
            "illegal transition {} -> {} for session {:?}",
            prev.as_str(),
            s.state.as_str(),
            s.id
        );
    }
    Ok(())
}

/// The journal as it lies on disk.
#[derive(Default)]
struct Journal {
    records: Vec<Session>,
    /// A last line that has no newline and is not a whole JSON value; empty when there is none.
    unfinished: Vec<u8>,
}

/// The file the journal path leads to, so that every name of one journal meets on one lock.
/// A journal that does not exist yet is followed through a dangling symlink and placed in its
/// resolved directory.
fn resolve(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    let mut path = path.to_path_buf();
    // As many links as the kernel follows; a loop fails at open.
    for _ in 0..40 {
        let Ok(target) = std::fs::read_link(&path) else {
            break;
        };
        // An absolute target replaces the whole path.
        path = path.parent().unwrap_or(Path::new("")).join(target);
    }
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return path;
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    match std::fs::canonicalize(dir) {
        Ok(dir) => dir.join(name),
        Err(_) => path,
    }
}

/// The file `<journal><suffix>` beside the journal.
fn beside(journal: &Path, suffix: &str) -> PathBuf {
    let mut name = journal.to_path_buf().into_os_string();
    name.push(suffix);
    name.into()
}

/// Read the journal; the caller holds a lock. A missing file is an empty journal.
fn read_journal(path: &Path) -> Result<Journal> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Journal::default()),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let mut journal = Journal::default();
    for (idx, line) in bytes.split_inclusive(|&b| b == b'\n').enumerate() {
        if line.trim_ascii().is_empty() {
            continue;
        }
        match serde_json::from_slice(line) {
            Ok(record) => journal.records.push(record),
            // A whole JSON value is not an unfinished write: it stays an error like any other
            // broken line.
            Err(_) if unfinished_line(line) == line => {
                journal.unfinished = line.to_vec();
            }
            Err(e) => {
                return Err(e).with_context(|| {
                    format!("corrupt journal line {} in {}", idx + 1, path.display())
                });
            }
        }
    }
    Ok(journal)
}

/// Cut the unfinished last line off the journal and keep its bytes in `<journal>.torn`.
fn set_aside(path: &Path, journal: &File, unfinished: &[u8]) -> Result<()> {
    let aside = beside(path, ".torn");
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&aside)
        .and_then(|mut file| {
            file.write_all(unfinished)?;
            file.write_all(b"\n")?;
            file.sync_all()
        })
        .with_context(|| format!("write {}", aside.display()))?;
    journal
        .metadata()
        .and_then(|meta| journal.set_len(meta.len() - unfinished.len() as u64))
        .and_then(|()| journal.sync_all())
        .with_context(|| format!("cut {}", path.display()))?;
    eprintln!(
        "warning: {}: {} bytes of an unfinished last line moved to {}",
        path.display(),
        unfinished.len(),
        aside.display()
    );
    Ok(())
}

/// Append `line` as a line of its own and fsync; on failure the journal keeps its old length.
fn append_line(journal: &mut File, line: &str) -> io::Result<()> {
    let len = journal.metadata()?.len();
    let mut bytes = Vec::with_capacity(line.len() + 2);
    if len > 0 {
        // A complete record may lack its newline: do not glue this one onto it.
        let mut last = [0u8];
        journal.seek(SeekFrom::Start(len - 1))?;
        journal.read_exact(&mut last)?;
        if last != *b"\n" {
            bytes.push(b'\n');
        }
    }
    bytes.extend_from_slice(line.as_bytes());
    bytes.push(b'\n');
    let written = journal.write_all(&bytes).and_then(|()| journal.sync_all());
    if written.is_err() {
        // If this fails too, the next writer finds an unfinished line and sets it aside.
        let _ = journal.set_len(len);
    }
    written
}

/// Take the writers' exclusive lock on the file beside `journal` (it holds no data); dropping the
/// returned file releases it.
fn lock_exclusive(journal: &Path) -> Result<File> {
    let path = beside(journal, ".lock");
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("open {}", path.display()))?;
    file.lock()
        .with_context(|| format!("lock {}", path.display()))?;
    Ok(file)
}

/// Open `journal` for appending, its unfinished last line set aside; the caller holds the lock.
fn open_for_append(journal: &Path, unfinished: &[u8]) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(journal)
        .with_context(|| format!("open {}", journal.display()))?;
    if !unfinished.is_empty() {
        set_aside(journal, &file, unfinished)?;
    }
    Ok(file)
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

/// The last line of `bytes` when a write never finished it: no newline, and not a whole JSON
/// value (maybe cut inside a character). Otherwise empty.
fn unfinished_line(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let last = &bytes[start..];
    if last.trim_ascii().is_empty() || serde_json::from_slice::<IgnoredAny>(last).is_ok() {
        &[]
    } else {
        last
    }
}

/// Append `line`, one JSON value, as a line of its own to the JSON-lines file at `path`, the way
/// the session journal is written: under the exclusive lock on `<path>.lock`, an unfinished last
/// line moved to `<path>.torn` first, fsynced, and the file left as it was when that fails. The
/// file and its directory are created when missing. What the line says is not checked.
pub fn append_record(path: &Path, line: &str) -> Result<()> {
    if line.contains('\n') || serde_json::from_str::<IgnoredAny>(line).is_err() {
        bail!("a record is one JSON value on one line");
    }
    create_parent(path)?;
    let path = resolve(path);
    let _lock = lock_exclusive(&path)?;
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let mut file = open_for_append(&path, unfinished_line(&bytes))?;
    append_line(&mut file, line).with_context(|| format!("append to {}", path.display()))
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
        // Parse eagerly so a corrupt journal fails here, not later.
        reg.read()?;
        Ok(reg)
    }

    /// Journal file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Take a reader's shared lock. No lock file means nothing was ever appended under one;
    /// a reader creates no files.
    fn lock_shared(journal: &Path) -> Result<Option<File>> {
        let path = beside(journal, ".lock");
        let file = match File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("open {}", path.display())),
        };
        file.lock_shared()
            .with_context(|| format!("lock {}", path.display()))?;
        Ok(Some(file))
    }

    /// The journal as it is now, read under the shared lock.
    fn read(&self) -> Result<Journal> {
        let journal = resolve(&self.path);
        let _lock = Self::lock_shared(&journal)?;
        read_journal(&journal)
    }

    /// Every record in file order (one per appended line).
    pub fn records(&self) -> Result<Vec<Session>> {
        let journal = self.read()?;
        if !journal.unfinished.is_empty() {
            eprintln!(
                "warning: {}: {} bytes of an unfinished last line ignored",
                self.path.display(),
                journal.unfinished.len()
            );
        }
        Ok(journal.records)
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
        let journal = resolve(&self.path);
        let _lock = lock_exclusive(&journal)?;
        let Journal {
            records,
            unfinished,
        } = read_journal(&journal)?;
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
        let mut file = open_for_append(&journal, &unfinished)?;
        append_line(&mut file, &line)
            .with_context(|| format!("append to {}", journal.display()))?;
        Ok(())
    }
}
