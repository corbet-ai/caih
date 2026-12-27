use std::collections::HashSet;
use std::path::Path;

use caih::{Confinement, HarnessCard, SandboxProfile, load_cards};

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

#[test]
fn embedded_cards_are_the_cards_of_the_repository() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("cards");
    assert_eq!(caih::embedded_cards().unwrap(), load_cards(&dir).unwrap());
}

#[test]
fn claude_declares_one_launch_for_each_confinement() {
    let cards = caih::embedded_cards().unwrap();
    let claude = cards.iter().find(|c| c.harness == "claude").unwrap();
    for wanted in [
        Some(Confinement::ReadOnly),
        Some(Confinement::Workspace),
        None,
    ] {
        let launches = claude.launches.iter().filter(|l| l.confinement == wanted);
        assert_eq!(launches.count(), 1, "{wanted:?}");
    }
    assert!(
        claude
            .env_extra
            .iter()
            .any(|name| name == "CARGO_TARGET_DIR")
    );
}

/// Without it the tool names in `--allowedTools` allow the file tools at any path.
#[test]
fn every_confined_claude_launch_is_restricted() {
    let cards = caih::embedded_cards().unwrap();
    let claude = cards.iter().find(|c| c.harness == "claude").unwrap();
    let confined = claude.launches.iter().filter(|l| l.confinement.is_some());
    for launch in confined {
        for flag in ["--restricted", "--safe-mode", "--strict-mcp-config"] {
            assert!(
                launch.argv.iter().any(|a| a == flag),
                "{}: no {flag}",
                launch.id
            );
        }
    }
}

#[test]
fn a_workspace_launch_names_the_sandbox_it_requires() {
    let cards = caih::embedded_cards().unwrap();
    let claude = cards.iter().find(|c| c.harness == "claude").unwrap();
    for (wanted, profile) in [
        (Confinement::ReadOnly, SandboxProfile::Reviewer),
        (Confinement::Workspace, SandboxProfile::Builder),
    ] {
        let launch = claude
            .launches
            .iter()
            .find(|l| l.confinement == Some(wanted))
            .unwrap();
        assert_eq!(launch.sandbox_profile, Some(profile), "{}", launch.id);
    }

    let cards = Path::new(env!("CARGO_MANIFEST_DIR")).join("cards");
    let good = std::fs::read_to_string(cards.join("claude.toml")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let without = good.replace("sandbox_profile = \"builder\"\n", "");
    std::fs::write(dir.path().join("claude.toml"), without).unwrap();
    let err = load_cards(dir.path()).unwrap_err().to_string();
    assert!(err.contains("claude-workspace"), "{err}");
}

#[test]
fn a_confined_launch_keeps_the_permission_checks() {
    let cards = Path::new(env!("CARGO_MANIFEST_DIR")).join("cards");
    let good = std::fs::read_to_string(cards.join("claude.toml")).unwrap();
    let load = |text: String| {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("claude.toml"), text).unwrap();
        load_cards(dir.path())
            .map(|_| ())
            .map_err(|e| format!("{e:#}"))
    };

    let off = good.replace(
        r#""--safe-mode", "--restricted""#,
        r#""--dangerously-skip-permissions""#,
    );
    let err = load(off).unwrap_err();
    assert!(err.contains("claude-read-only"), "{err}");

    let bypass = good.replace(r#""acceptEdits""#, r#""bypassPermissions""#);
    let err = load(bypass).unwrap_err();
    assert!(err.contains("claude-workspace"), "{err}");

    let unknown = good.replace(r#"confinement = "read-only""#, r#"confinement = "mostly""#);
    let err = load(unknown).unwrap_err();
    assert!(err.contains("unknown variant"), "{err}");
}

/// The `claude` card of this repository, its text changed by `edit`, beside a broken card.
fn card_dir(edit: impl FnOnce(String) -> String) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/cards/claude.toml"));
    std::fs::write(dir.path().join("claude.toml"), edit(text.unwrap())).unwrap();
    std::fs::write(dir.path().join("broken.toml"), "not a card").unwrap();
    dir
}

#[test]
fn a_reader_that_starts_nothing_passes_over_an_added_field_and_names_it() {
    let dir = card_dir(|text| {
        let text = format!("schema = \"1.3\"\nadded = 1\n{text}");
        text.replacen("brief_via = ", "also_added = true\nbrief_via = ", 1)
            .replacen("[usage]", "[origin_of_nothing]\nx = 1\n\n[usage]", 1)
    });
    let (card, unknown) = caih::read_card(dir.path(), "claude").unwrap();
    assert_eq!(
        (card.harness.as_str(), card.schema.as_deref()),
        ("claude", Some("1.3"))
    );
    assert_eq!(
        unknown,
        ["added", "launches.0.also_added", "origin_of_nothing"]
    );

    // A launcher refuses the same card.
    std::fs::remove_file(dir.path().join("broken.toml")).unwrap();
    let error = format!("{:#}", load_cards(dir.path()).unwrap_err());
    assert!(error.contains("unknown field `added`"), "{error}");
}

#[test]
fn another_major_schema_and_a_value_not_understood_are_refused_by_name() {
    type Edit = fn(String) -> String;
    let cases: [(Edit, &str); 5] = [
        (|t| format!("schema = \"2.0\"\n{t}"), "card schema \"2.0\""),
        (|t| format!("schema = \"0.9\"\n{t}"), "card schema \"0.9\""),
        (|t| format!("schema = 1\n{t}"), "card schema 1 is not"),
        (
            |t| format!("schema = \"+1.0\"\n{t}"),
            "card schema \"+1.0\"",
        ),
        (
            |t| t.replacen("brief_via = \"stdin\"", "brief_via = \"carrier-pigeon\"", 1),
            "carrier-pigeon",
        ),
    ];
    for (edit, needle) in cases {
        let dir = card_dir(edit);
        let error = format!("{:#}", caih::read_card(dir.path(), "claude").unwrap_err());
        assert!(error.contains(needle), "{needle}: {error}");
        std::fs::remove_file(dir.path().join("broken.toml")).unwrap();
        let strict = format!("{:#}", load_cards(dir.path()).unwrap_err());
        assert!(strict.contains(needle), "{needle}: {strict}");
    }
    let dir = card_dir(|t| t);
    assert!(caih::read_card(dir.path(), "../claude").is_err());
    assert!(caih::read_card(dir.path(), "nobody").is_err());
}

#[test]
fn crate_package_excludes_all_helper_folders() {
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .expect("read Cargo.toml");
    let value: toml::Value = toml::from_str(&manifest).expect("parse Cargo.toml");
    let exclude: Vec<&str> = value["package"]["exclude"]
        .as_array()
        .expect("package.exclude array")
        .iter()
        .map(|v| v.as_str().expect("string entry"))
        .collect();
    for dir in [
        "/cage",
        "/cant",
        "/ccdx",
        "/cgmn",
        "/cgrk",
        "/clcd",
        "/cocd",
        "/sessions",
    ] {
        assert!(exclude.contains(&dir), "missing {dir} in {exclude:?}");
    }
}
