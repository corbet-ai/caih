//! A journal whose last line was not finished: by an older writer, a full disk or a power cut.

use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// `caih sessions <args>` on `journal`, not yet run.
fn sessions(journal: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_caih"));
    cmd.arg("sessions")
        .args(args)
        .arg("--sessions-file")
        .arg(journal)
        .arg("--cards-dir")
        .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("cards"));
    cmd
}

fn declare(journal: &Path, id: &str) -> Command {
    sessions(
        journal,
        &[
            "declare",
            "--id",
            id,
            "--harness",
            "claude",
            "--launch",
            "claude-local",
            "--note",
            "über",
        ],
    )
}

fn succeed(mut cmd: Command) -> Output {
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

/// The ids `list` shows, in order.
fn listed(journal: &Path) -> Vec<String> {
    let out = succeed(sessions(journal, &["list"]));
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| l.split(' ').next().unwrap().to_owned())
        .collect()
}

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

#[test]
fn a_whole_record_without_newline_is_kept_and_not_glued_to_the_next() {
    let tmp = tempfile::tempdir().unwrap();
    let journal = tmp.path().join("sessions.jsonl");
    succeed(declare(&journal, "a"));
    let mut bytes = read(&journal);
    assert_eq!(bytes.pop(), Some(b'\n'));
    std::fs::write(&journal, &bytes).unwrap();

    assert_eq!(listed(&journal), ["a"]);
    succeed(declare(&journal, "b"));
    assert_eq!(listed(&journal), ["a", "b"]);
    assert_eq!(read(&journal).iter().filter(|&&b| b == b'\n').count(), 2);
}

#[test]
fn a_failed_write_leaves_the_journal_as_it_was() {
    let tmp = tempfile::tempdir().unwrap();
    let journal = tmp.path().join("sessions.jsonl");
    succeed(declare(&journal, "a"));
    let before = read(&journal);

    // A file size limit 50 bytes past the journal stands in for a full disk: the next record
    // is written in part, then the write fails.
    let limit = before.len() as libc::rlim_t + 50;
    let mut cmd = declare(&journal, "b");
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            let size = libc::rlimit {
                rlim_cur: limit,
                rlim_max: limit,
            };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &size) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("append to"), "{stderr}");
    assert_eq!(read(&journal), before);

    succeed(declare(&journal, "b"));
    assert_eq!(listed(&journal), ["a", "b"]);
}

#[test]
fn a_half_record_is_ignored_by_readers_and_set_aside_by_the_next_writer() {
    let tmp = tempfile::tempdir().unwrap();
    let journal = tmp.path().join("sessions.jsonl");
    succeed(declare(&journal, "a"));
    let whole = read(&journal);
    // Cut inside the two bytes of the note's first letter.
    let cut = whole.windows(2).position(|w| w == "ü".as_bytes()).unwrap() + 1;
    let half = &whole[..cut];
    let damaged = [whole.as_slice(), half].concat();
    std::fs::write(&journal, &damaged).unwrap();

    let out = succeed(sessions(&journal, &["list"]));
    let warning = String::from_utf8_lossy(&out.stderr);
    assert!(
        warning.contains("unfinished last line ignored"),
        "{warning}"
    );
    assert_eq!(listed(&journal), ["a"]);
    assert_eq!(read(&journal), damaged, "a reader changes nothing");

    let out = succeed(declare(&journal, "b"));
    let warning = String::from_utf8_lossy(&out.stderr);
    assert!(warning.contains("sessions.jsonl.torn"), "{warning}");
    assert_eq!(listed(&journal), ["a", "b"]);
    let mut aside = half.to_vec();
    aside.push(b'\n');
    assert_eq!(read(&tmp.path().join("sessions.jsonl.torn")), aside);
}

#[test]
fn a_symlink_and_its_target_share_one_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let real = tmp.path().join("real").join("sessions.jsonl");
    std::fs::create_dir(tmp.path().join("real")).unwrap();
    let link = tmp.path().join("link.jsonl");
    std::os::unix::fs::symlink("real/sessions.jsonl", &link).unwrap();
    let lock = std::fs::File::create(tmp.path().join("real").join("sessions.jsonl.lock")).unwrap();

    // Once while the journal does not exist yet (a dangling link), once after.
    for id in ["a", "b"] {
        lock.lock().unwrap();
        let mut writer = declare(&link, id).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(
            writer.try_wait().unwrap().is_none(),
            "{id}: did not wait for the lock beside the target"
        );
        lock.unlock().unwrap();
        assert!(writer.wait().unwrap().success());
    }
    assert_eq!(listed(&real), ["a", "b"]);
    assert!(!tmp.path().join("link.jsonl.lock").exists());
}

#[test]
fn an_empty_order_id_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let journal = tmp.path().join("sessions.jsonl");
    let mut cmd = declare(&journal, "a");
    cmd.args(["--order-id", ""]);
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("order_id must not be empty"), "{stderr}");
    assert!(!journal.exists());

    // A record an older writer left with an empty order id still changes state.
    succeed(declare(&journal, "old"));
    let text = String::from_utf8(read(&journal)).unwrap();
    std::fs::write(
        &journal,
        text.replace(r#""note""#, r#""order_id":"","note""#),
    )
    .unwrap();
    succeed(sessions(
        &journal,
        &["set-state", "--id", "old", "--state", "running"],
    ));
}

#[test]
fn a_whole_value_that_is_not_a_record_is_refused_not_set_aside() {
    let tmp = tempfile::tempdir().unwrap();
    let journal = tmp.path().join("sessions.jsonl");
    succeed(declare(&journal, "a"));
    let damaged = [read(&journal).as_slice(), br#"{"id":"x","surprise":1}"#].concat();
    std::fs::write(&journal, &damaged).unwrap();

    for mut cmd in [sessions(&journal, &["list"]), declare(&journal, "b")] {
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("corrupt journal line 2"), "{stderr}");
    }
    assert_eq!(read(&journal), damaged);
    assert!(!tmp.path().join("sessions.jsonl.torn").exists());
}

#[test]
fn another_journal_is_appended_the_same_way() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("new/results.jsonl");
    caih::append_record(&path, r#"{"n":1}"#).unwrap();
    // A writer that died mid-line, then a whole record without its newline.
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    std::io::Write::write_all(&mut file, br#"{"n":"#).unwrap();
    caih::append_record(&path, r#"{"n":2}"#).unwrap();
    std::io::Write::write_all(&mut file, br#"{"n":3}"#).unwrap();
    caih::append_record(&path, r#"{"n":4}"#).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "{\"n\":1}\n{\"n\":2}\n{\"n\":3}\n{\"n\":4}\n"
    );
    let aside = std::fs::read_to_string(dir.path().join("new/results.jsonl.torn")).unwrap();
    assert_eq!(aside, "{\"n\":\n");
    assert!(dir.path().join("new/results.jsonl.lock").exists());

    for bad in ["", "not json", "{\"n\":5}\n", "{}\n{}"] {
        assert!(caih::append_record(&path, bad).is_err(), "{bad:?}");
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 4);
}

#[test]
fn writers_at_the_same_time_lose_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("results.jsonl");
    std::thread::scope(|scope| {
        for writer in 0..8 {
            let path = &path;
            scope.spawn(move || {
                for n in 0..25 {
                    let line = format!("{{\"writer\":{writer},\"n\":{n}}}");
                    caih::append_record(path, &line).unwrap();
                }
            });
        }
    });
    let text = std::fs::read_to_string(&path).unwrap();
    let lines: std::collections::HashSet<&str> = text.lines().collect();
    assert_eq!(lines.len(), 200);
}
