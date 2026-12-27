use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use caih::sessions::{Session, SessionRegistry, SessionState, now_rfc3339, validate_note};
use caih::{HarnessCard, load_cards};

const T0: &str = "2026-12-21T10:00:00Z";
const T1: &str = "2026-12-21T10:05:00Z";
const T2: &str = "2026-12-21T10:10:00Z";

fn cards_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("cards")
}

fn cards() -> Vec<HarnessCard> {
    load_cards(&cards_dir()).expect("load cards")
}

/// The first `n` distinct harnesses that declare launches, with one real launch id each.
fn real_pairs(n: usize) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for card in cards() {
        if let Some(launch) = card.launches.first() {
            out.push((card.harness.clone(), launch.id.clone()));
            if out.len() == n {
                break;
            }
        }
    }
    assert_eq!(out.len(), n, "need {n} cards with launches");
    out
}

fn session(id: &str, harness: &str, launch: &str, state: SessionState, at: &str) -> Session {
    Session {
        id: id.to_string(),
        harness: harness.to_string(),
        launch_id: launch.to_string(),
        state,
        created_at: T0.to_string(),
        updated_at: at.to_string(),
        order_id: None,
        note: None,
    }
}

fn registry(dir: &tempfile::TempDir) -> SessionRegistry {
    SessionRegistry::open(
        dir.path().join("nested").join("sessions.jsonl"),
        &cards_dir(),
    )
    .expect("open registry")
}

fn journal_lines(dir: &tempfile::TempDir) -> usize {
    let path = dir.path().join("nested").join("sessions.jsonl");
    match std::fs::read_to_string(path) {
        Ok(s) => s.lines().filter(|l| !l.trim().is_empty()).count(),
        Err(_) => 0,
    }
}

#[test]
fn declare_and_list_round_trip_two_cards() {
    let tmp = tempfile::tempdir().unwrap();
    let reg = registry(&tmp);
    let pairs = real_pairs(2);
    for (i, (harness, launch)) in pairs.iter().enumerate() {
        let s = session(
            &format!("s{i}"),
            harness,
            launch,
            SessionState::Declared,
            T0,
        );
        reg.append(&s).unwrap();
    }
    let listed = reg.list().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, "s0");
    assert_eq!(listed[1].id, "s1");
    for (i, (harness, launch)) in pairs.iter().enumerate() {
        assert_eq!(listed[i].harness, *harness);
        assert_eq!(listed[i].launch_id, *launch);
        assert_eq!(listed[i].state, SessionState::Declared);
        assert_eq!(
            reg.by_id(&format!("s{i}")).unwrap().unwrap().id,
            format!("s{i}")
        );
    }
    assert!(reg.by_id("missing").unwrap().is_none());
}

#[test]
fn legal_lifecycle_persists_latest_state_three_lines() {
    let tmp = tempfile::tempdir().unwrap();
    let reg = registry(&tmp);
    let (harness, launch) = real_pairs(1).remove(0);
    reg.append(&session("s", &harness, &launch, SessionState::Declared, T0))
        .unwrap();
    reg.append(&session("s", &harness, &launch, SessionState::Running, T1))
        .unwrap();
    reg.append(&session("s", &harness, &launch, SessionState::Finished, T2))
        .unwrap();

    assert_eq!(journal_lines(&tmp), 3);
    let listed = reg.list().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, SessionState::Finished);
    assert_eq!(listed[0].updated_at, T2);
    assert_eq!(listed[0].created_at, T0);
    assert_eq!(reg.records().unwrap().len(), 3);
}

#[test]
fn illegal_transitions_and_unknown_names_append_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let reg = registry(&tmp);
    let pairs = real_pairs(2);
    let (h0, l0) = &pairs[0];
    let (h1, _l1) = &pairs[1];

    // A finished session, then an attempt to go back to running.
    reg.append(&session("done", h0, l0, SessionState::Declared, T0))
        .unwrap();
    reg.append(&session("done", h0, l0, SessionState::Finished, T1))
        .unwrap();

    let err = reg
        .append(&session("done", h0, l0, SessionState::Running, T2))
        .unwrap_err();
    assert!(err.to_string().contains("illegal transition"), "{err:#}");
    // Declared -> TimedOut is illegal.
    reg.append(&session("fresh", h0, l0, SessionState::Declared, T0))
        .unwrap();
    let before = journal_lines(&tmp);
    let err = reg
        .append(&session("fresh", h0, l0, SessionState::TimedOut, T1))
        .unwrap_err();
    assert!(err.to_string().contains("illegal transition"), "{err:#}");
    // Unknown harness.
    let err = reg
        .append(&session(
            "x",
            "no-such-harness",
            l0,
            SessionState::Declared,
            T0,
        ))
        .unwrap_err();
    assert!(err.to_string().contains("unknown harness"), "{err:#}");
    // Unknown launch.
    let err = reg
        .append(&session(
            "x",
            h0,
            "no-such-launch",
            SessionState::Declared,
            T0,
        ))
        .unwrap_err();
    assert!(err.to_string().contains("unknown launch"), "{err:#}");
    // Mismatched (harness, launch) pair: h1 with h0's launch id.
    let err = reg
        .append(&session("x", h1, l0, SessionState::Declared, T0))
        .unwrap_err();
    assert!(err.to_string().contains("unknown launch"), "{err:#}");
    // Moving an existing session to a different card is refused.
    let err = reg
        .append(&session("done", h1, l0, SessionState::Declared, T2))
        .unwrap_err();
    assert!(err.to_string().contains("cannot move"), "{err:#}");

    assert_eq!(journal_lines(&tmp), before, "no line appended");
}

#[test]
fn unknown_state_string_is_rejected() {
    assert!(SessionState::parse("bogus").is_none());
    assert!(SessionState::parse("timed-out").is_some());
    let err = serde_json::from_str::<Session>(
        r#"{"id":"a","harness":"h","launch_id":"l","state":"bogus",
            "created_at":"2026-12-21T10:00:00Z","updated_at":"2026-12-21T10:00:00Z"}"#,
    )
    .unwrap_err();
    assert!(err.to_string().contains("unknown variant"), "{err}");
}

#[test]
fn terminal_states_accept_nothing_further() {
    for state in [
        SessionState::Finished,
        SessionState::Failed,
        SessionState::TimedOut,
        SessionState::Interrupted,
    ] {
        assert!(state.is_terminal());
        for next in [
            SessionState::Declared,
            SessionState::Running,
            SessionState::Finished,
            SessionState::Failed,
            SessionState::TimedOut,
            SessionState::Interrupted,
        ] {
            assert!(!state.can_transition_to(next), "{state:?} -> {next:?}");
        }
    }
    assert!(SessionState::Declared.can_transition_to(SessionState::Running));
    assert!(SessionState::Running.can_transition_to(SessionState::TimedOut));
    assert!(!SessionState::Declared.can_transition_to(SessionState::TimedOut));
}

#[test]
fn corrupt_journal_line_names_the_line_and_does_not_panic() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("sessions.jsonl");
    let (harness, launch) = real_pairs(1).remove(0);
    let good = session("s", &harness, &launch, SessionState::Declared, T0);
    let good_line = serde_json::to_string(&good).unwrap();
    std::fs::write(&path, format!("{good_line}\n{{not json\n{good_line}\n")).unwrap();
    let err = SessionRegistry::open(&path, &cards_dir()).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("line 2"), "expected line 2 in: {msg}");
    assert!(msg.contains("corrupt journal line"), "{msg}");
}

#[test]
fn note_validation_rejects_long_and_control_chars() {
    assert!(validate_note("fine note").is_ok());
    assert!(validate_note(&"x".repeat(120)).is_ok());
    let long = "x".repeat(121);
    assert!(
        validate_note(&long)
            .unwrap_err()
            .to_string()
            .contains("max")
    );
    assert!(
        validate_note("bell\u{7}")
            .unwrap_err()
            .to_string()
            .contains("control")
    );

    let tmp = tempfile::tempdir().unwrap();
    let reg = registry(&tmp);
    let (harness, launch) = real_pairs(1).remove(0);
    let mut s = session("s", &harness, &launch, SessionState::Declared, T0);
    s.note = Some(long);
    assert!(reg.append(&s).is_err());
    s.note = Some("line\nbreak".to_string());
    assert!(reg.append(&s).is_err());
    assert_eq!(journal_lines(&tmp), 0);
}

#[test]
fn timestamps_must_be_rfc3339_utc() {
    let tmp = tempfile::tempdir().unwrap();
    let reg = registry(&tmp);
    let (harness, launch) = real_pairs(1).remove(0);
    for bad in [
        "2026-12-21 10:00:00",
        "2026-12-21T10:00:00",
        "2026-13-01T00:00:00Z",
        "2026-12-21T10:00:00+01:00",
        "not a date",
    ] {
        let mut s = session("s", &harness, &launch, SessionState::Declared, bad);
        s.created_at = T0.to_string();
        assert!(reg.append(&s).is_err(), "accepted bad timestamp {bad:?}");
    }
    assert_eq!(journal_lines(&tmp), 0);
    // The clock helper produces a strict UTC stamp.
    let now = now_rfc3339().unwrap();
    assert!(now.ends_with('Z'), "{now}");
    assert_eq!(now.len(), 20, "{now}");
}

#[test]
fn cli_declare_then_list_json_round_trips() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("sessions.jsonl");
    let (harness, launch) = real_pairs(1).remove(0);
    let bin = env!("CARGO_BIN_EXE_caih");

    let out = Command::new(bin)
        .args([
            "sessions",
            "declare",
            "--id",
            "cli-1",
            "--harness",
            &harness,
        ])
        .args(["--launch", &launch, "--note", "from cli"])
        .arg("--sessions-file")
        .arg(&file)
        .arg("--cards-dir")
        .arg(cards_dir())
        .output()
        .expect("run declare");
    assert!(
        out.status.success(),
        "declare failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let out = Command::new(bin)
        .args(["sessions", "list", "--json", "--sessions-file"])
        .arg(&file)
        .arg("--cards-dir")
        .arg(cards_dir())
        .output()
        .expect("run list");
    assert!(out.status.success());
    let listed: Vec<Session> = serde_json::from_slice(&out.stdout).expect("parse list json");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "cli-1");
    assert_eq!(listed[0].harness, harness);
    assert_eq!(listed[0].launch_id, launch);
    assert_eq!(listed[0].state, SessionState::Declared);
    assert_eq!(listed[0].note.as_deref(), Some("from cli"));

    // Text listing: id harness launch state updated_at.
    let out = Command::new(bin)
        .args(["sessions", "list", "--sessions-file"])
        .arg(&file)
        .arg("--cards-dir")
        .arg(cards_dir())
        .output()
        .expect("run list");
    let line = String::from_utf8(out.stdout).unwrap();
    let fields: Vec<&str> = line.split_whitespace().collect();
    assert_eq!(fields[0], "cli-1");
    assert_eq!(fields[1], harness);
    assert_eq!(fields[2], launch);
    assert_eq!(fields[3], "declared");

    // set-state: illegal from declared to timed-out -> exit 1, nothing appended.
    let out = Command::new(bin)
        .args([
            "sessions",
            "set-state",
            "--id",
            "cli-1",
            "--state",
            "timed-out",
        ])
        .arg("--sessions-file")
        .arg(&file)
        .arg("--cards-dir")
        .arg(cards_dir())
        .output()
        .expect("run set-state");
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("illegal transition"));
    assert_eq!(std::fs::read_to_string(&file).unwrap().lines().count(), 1);

    // Legal running -> finished.
    for state in ["running", "finished"] {
        let out = Command::new(bin)
            .args(["sessions", "set-state", "--id", "cli-1", "--state", state])
            .arg("--sessions-file")
            .arg(&file)
            .arg("--cards-dir")
            .arg(cards_dir())
            .output()
            .expect("run set-state");
        assert!(
            out.status.success(),
            "{state}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap().lines().count(), 3);
}

#[test]
fn cli_usage_errors_exit_two() {
    let bin = env!("CARGO_BIN_EXE_caih");
    for args in [
        vec!["sessions", "bogus"],
        vec!["sessions", "list", "--bogus"],
        vec!["sessions", "declare", "--id", "x"],
        vec!["sessions", "set-state", "--id", "x", "--state", "bogus"],
    ] {
        let out = Command::new(bin)
            .args(&args)
            .arg("--cards-dir")
            .arg(cards_dir())
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

/// Hold the journal's lock as another writer would, start `work`, and require that it does not
/// finish until the lock is released.
fn assert_waits_for_the_lock(dir: &tempfile::TempDir, work: impl FnOnce() + Send + 'static) {
    let lock =
        std::fs::File::create(dir.path().join("nested").join("sessions.jsonl.lock")).unwrap();
    lock.lock().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        work();
        tx.send(()).unwrap();
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(500)).is_err(),
        "did not wait for the journal lock"
    );
    lock.unlock().unwrap();
    rx.recv().expect("never got the released lock");
    worker.join().unwrap();
}

#[test]
fn append_and_read_wait_for_the_journal_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let reg = registry(&tmp);
    let (harness, launch) = real_pairs(1).remove(0);
    let first = session("s", &harness, &launch, SessionState::Declared, T0);

    let writer = reg.clone();
    assert_waits_for_the_lock(&tmp, move || writer.append(&first).unwrap());
    assert_eq!(journal_lines(&tmp), 1);

    assert_waits_for_the_lock(&tmp, move || assert_eq!(reg.records().unwrap().len(), 1));
}

#[test]
fn concurrent_writers_record_one_declaration_per_id() {
    const WRITERS: usize = 8;
    const IDS: usize = 10;
    let tmp = tempfile::tempdir().unwrap();
    let reg = registry(&tmp);
    let (harness, launch) = real_pairs(1).remove(0);
    for id in 0..IDS {
        let s = session(
            &format!("s{id}"),
            &harness,
            &launch,
            SessionState::Declared,
            T0,
        );
        let barrier = std::sync::Barrier::new(WRITERS);
        let accepted = std::thread::scope(|scope| {
            let writers: Vec<_> = (0..WRITERS)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        reg.append(&s).is_ok()
                    })
                })
                .collect();
            writers
                .into_iter()
                .filter_map(|w| w.join().unwrap().then_some(()))
                .count()
        });
        assert_eq!(accepted, 1, "s{id} was declared more than once");
    }
    assert_eq!(journal_lines(&tmp), IDS);
}

#[test]
fn new_session_must_start_declared() {
    let tmp = tempfile::tempdir().unwrap();
    let reg = registry(&tmp);
    let (h, l) = real_pairs(1).remove(0);
    for state in [
        SessionState::Running,
        SessionState::Finished,
        SessionState::Failed,
        SessionState::TimedOut,
        SessionState::Interrupted,
    ] {
        let err = reg
            .append(&session("s", &h, &l, state, T0))
            .expect_err("non-declared initial state must fail");
        assert!(err.to_string().contains("declared"), "{state:?}: {err:#}");
    }
    assert_eq!(journal_lines(&tmp), 0);
}

#[test]
fn session_id_rejects_whitespace_and_control_chars() {
    let tmp = tempfile::tempdir().unwrap();
    let reg = registry(&tmp);
    let (h, l) = real_pairs(1).remove(0);
    for bad_id in ["a b", "a\nb", "a\tb", "a\u{7}b"] {
        assert!(
            reg.append(&session(bad_id, &h, &l, SessionState::Declared, T0))
                .is_err(),
            "accepted bad id {bad_id:?}"
        );
    }
    assert_eq!(journal_lines(&tmp), 0);

    let bin = env!("CARGO_BIN_EXE_caih");
    let file = tmp.path().join("nested").join("sessions.jsonl");
    let out = Command::new(bin)
        .args([
            "sessions",
            "declare",
            "--id",
            "a b\nfake",
            "--harness",
            &h,
            "--launch",
            &l,
        ])
        .arg("--sessions-file")
        .arg(&file)
        .arg("--cards-dir")
        .arg(cards_dir())
        .output()
        .expect("run declare");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(journal_lines(&tmp), 0);
}
