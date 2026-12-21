use std::collections::HashSet;
use std::path::Path;

use caih::{HarnessCard, load_cards};

#[test]
fn repo_harness_cards_parse_and_have_unique_ids() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("cards");
    let cards: Vec<HarnessCard> = load_cards(&dir).expect("cards must parse and validate");
    assert_eq!(cards.len(), 8, "expected 8 harness cards");

    let ids: HashSet<&str> = cards.iter().map(|c| c.harness.as_str()).collect();
    assert_eq!(ids.len(), cards.len());
    for expected in [
        "agy",
        "claude",
        "claude-fla",
        "claude-free",
        "claude-go",
        "claude-notebook",
        "codex",
        "opencode",
    ] {
        assert!(ids.contains(expected), "missing harness card {expected}");
    }

    for card in &cards {
        assert!(
            !card.binary.starts_with("/home/"),
            "personal path in binary: {}",
            card.binary
        );
    }
}

#[test]
fn harness_card_rejects_mismatched_stem_and_bad_origin() {
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("other.toml");
    std::fs::write(
        &bad,
        r#"
harness = "demo"
binary = "demo"
version = "1.0"
headless = "demo -p"
model_flag = "--model"
list_models = "none"
permissions_flag = "none"
environment = []
login = "none"
quota_reading = "none"
notes = ""

[output]
flag = "--json"
final_text = "unverified"
input_tokens = "unverified"
output_tokens = "unverified"
cache_tokens = "unverified"
cost = "unverified"
duration = "unverified"
error_kind = "unverified"

[exit_codes]
headless_run = "unverified"

[origin]
binary = "read"
version = "read"
headless = "unverified"
model_flag = "read"
list_models = "read"
permissions_flag = "read"
environment = "unverified"
login = "read"
quota_reading = "read"
notes = "read"

[origin.output]
flag = "read"
final_text = "unverified"
input_tokens = "unverified"
output_tokens = "unverified"
cache_tokens = "unverified"
cost = "unverified"
duration = "unverified"
error_kind = "unverified"

[origin.exit_codes]
headless_run = "unverified"
"#,
    )
    .unwrap();
    let err = load_cards(dir.path()).unwrap_err();
    assert!(err.to_string().contains("filename stem"), "{err}");
}

#[test]
fn harness_card_rejects_a_brief_passed_in_argv() {
    let cards = Path::new(env!("CARGO_MANIFEST_DIR")).join("cards");
    let good = std::fs::read_to_string(cards.join("claude.toml")).unwrap();
    assert!(good.contains(r#"brief_via = "stdin""#));
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("claude.toml"),
        good.replace(r#"brief_via = "stdin""#, r#"brief_via = "arg""#),
    )
    .unwrap();
    let err = load_cards(dir.path()).unwrap_err();
    assert!(format!("{err:#}").contains("unknown variant"), "{err:#}");
}
