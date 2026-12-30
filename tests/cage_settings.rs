//! The example cage settings in `ccdx/` and `cgmn/`, sourced with a fake home.
//! The packaged crate excludes those folders, so a missing file skips the test;
//! in a repository checkout the files are always there and are fully checked.

use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_file(rel: &str) -> Option<PathBuf> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    path.exists().then_some(path)
}

/// Source a settings file in bash with `HOME` at `home`; `None` when bash is absent.
fn source(settings: &Path, home: &Path) -> Option<std::process::Output> {
    // The cage sources settings under `set -e`; mirror that here.
    let script = r#"
set -e
. "$1"
printf 'see=%s\n' "${see[*]:-}"
printf 'pass=%s\n' "${pass[*]:-}"
printf 'program=%s\n' "${program:-}"
printf 'write=%s\n' "${write[*]:-}"
printf 'codex_home=%s\n' "${CODEX_HOME:-}"
"#;
    Command::new("bash")
        .arg("-c")
        .arg(script)
        .arg("_")
        .arg(settings)
        .env("HOME", home)
        .env("XDG_RUNTIME_DIR", home)
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .ok()
}

#[test]
fn codex_cage_copy_has_an_empty_refresh_token_and_mode_0600() {
    let Some(script) = repo_file("ccdx/test-cage.sh") else {
        return;
    };
    let Ok(out) = Command::new("bash").arg(&script).output() else {
        return; // no bash on this machine: nothing to source the settings with
    };
    assert!(
        out.status.success(),
        "test-cage.sh failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("an empty refresh token"), "{text}");
    assert!(text.contains("0600"), "{text}");
}

#[test]
fn codex_cage_settings_refuse_without_a_login_file() {
    let Some(settings) = repo_file("ccdx/cage.sh") else {
        return;
    };
    let home = tempfile::tempdir().unwrap();
    let Some(out) = source(&settings, home.path()) else {
        return;
    };
    assert!(
        !out.status.success(),
        "settings sourced without a login file"
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("no login file"), "{err}");
}

#[test]
fn agy_cage_settings_show_only_the_oauth_token() {
    let Some(settings) = repo_file("cgmn/cage.sh") else {
        return;
    };
    let home = tempfile::tempdir().unwrap();
    let Some(out) = source(&settings, home.path()) else {
        return;
    };
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let token = home
        .path()
        .join(".gemini/antigravity-cli/antigravity-oauth-token");
    let wanted = format!("see={}", token.display());
    assert!(text.contains(&wanted), "{text}");
    for line in ["pass=\n", "program=\n", "write=\n", "codex_home=\n"] {
        assert!(text.contains(line), "unexpected {line:?} in {text}");
    }
}
