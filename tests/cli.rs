use std::path::PathBuf;
use std::process::Command;

use caih::{HarnessCard, load_cards};

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_caih"))
}

fn cards_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("cards")
}

/// How many cards lie there. Which ones they are is held in `tests/cards.rs` alone.
fn card_files() -> usize {
    std::fs::read_dir(cards_dir())
        .expect("read cards")
        .filter(|f| {
            f.as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|e| e == "toml")
        })
        .count()
}

#[test]
fn cards_lists_all_with_header_and_four_fields() {
    let dir = cards_dir();
    let cards = load_cards(&dir).expect("load cards");
    assert_eq!(cards.len(), card_files());

    let out = bin()
        .arg("cards")
        .arg("--cards-dir")
        .arg(&dir)
        .output()
        .expect("run caih cards");
    assert!(
        out.status.success(),
        "caih cards failed: status={:?} stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).expect("utf8");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 1 + cards.len(), "header + one line per card");
    let header = lines[0];
    let h_idx = header.find("harness").expect("header has harness");
    let b_idx = header.find("binary").expect("header has binary");
    let m_idx = header.find("model_flag").expect("header has model_flag");
    let q_idx = header
        .find("quota_reading")
        .expect("header has quota_reading");
    assert!(
        h_idx < b_idx && b_idx < m_idx && m_idx < q_idx,
        "header column order"
    );
    for line in &lines[1..] {
        // Four fields present: harness, binary, model_flag, quota_reading.
        let parts: Vec<&str> = line.split_whitespace().collect();
        assert!(parts.len() >= 4, "expected at least 4 fields: {line:?}");
    }
    for c in &cards {
        assert!(
            stdout.contains(&c.harness)
                && stdout.contains(&c.binary)
                && stdout.contains(&c.model_flag)
                && stdout.contains(&c.quota_reading),
            "missing card fields for {} in:\n{stdout}",
            c.harness
        );
    }
}

#[test]
fn cards_json_round_trips_load_cards() {
    let dir = cards_dir();
    let cards = load_cards(&dir).expect("load cards");

    let out = bin()
        .arg("cards")
        .arg("--cards-dir")
        .arg(&dir)
        .arg("--json")
        .output()
        .expect("run caih cards --json");
    assert!(
        out.status.success(),
        "caih cards --json failed: status={:?} stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: Vec<HarnessCard> = serde_json::from_slice(&out.stdout).expect("parse json output");
    assert_eq!(parsed, cards);
}

#[test]
fn validate_prints_ok_count() {
    let dir = cards_dir();
    let out = bin()
        .arg("validate")
        .arg("--cards-dir")
        .arg(&dir)
        .output()
        .expect("run caih validate");
    assert!(
        out.status.success(),
        "caih validate failed: status={:?} stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).expect("utf8");
    assert_eq!(stdout.trim(), format!("ok: {} cards", card_files()));
}

#[test]
fn missing_dir_is_nonzero_exit() {
    let missing = cards_dir().join("no-such-dir");
    let out = bin()
        .arg("cards")
        .arg("--cards-dir")
        .arg(&missing)
        .output()
        .expect("run caih cards missing dir");
    assert!(
        !out.status.success(),
        "expected non-zero exit for missing dir, got {:?}",
        out.status.code()
    );
    let code = out.status.code().unwrap_or(-1);
    assert!(code == 1 || code == 2, "unexpected exit code {code}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("cards directory not found"),
        "stderr should mention missing dir, got: {stderr}"
    );
}
