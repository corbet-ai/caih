//! What a launcher does with the `requires_env` of `cait render`: it refuses before anything
//! starts, passes on what is named and nothing else, and says names, never a value.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::process::Command;
use std::time::Duration;

use caih::proc::{self, Spec};
use caih::{ErrorInfo, RequiresEnv, required_env};

const MARKER: &str = "marker-7f3a-value";
/// These tests are not about time: a budget that cannot run out, however busy the machine.
const NO_LIMIT: Duration = Duration::from_secs(u32::MAX as u64);

fn requires(server: &str, names: &[&str]) -> RequiresEnv {
    let names = names.iter().map(|n| (*n).to_owned()).collect();
    RequiresEnv::from([(server.to_owned(), names)])
}

fn parent(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs.iter().map(|(k, v)| (k.into(), v.into())).collect()
}

#[test]
fn a_missing_or_empty_variable_is_refused_by_server_and_name() {
    let requires = requires("search", &["SEARCH_KEY", "SEARCH_URL"]);
    for pairs in [
        &[("SEARCH_KEY", MARKER)][..],
        &[("SEARCH_KEY", MARKER), ("SEARCH_URL", "")],
    ] {
        let error = required_env(&requires, &[], parent(pairs)).unwrap_err();
        assert_eq!(
            (error.server.as_str(), error.variable.as_str()),
            ("search", "SEARCH_URL")
        );
        let said = format!("{error} {error:?}");
        assert!(said.contains("not set or is empty"), "{said}");
        assert!(!said.contains(MARKER), "{said}");
        let recorded = serde_json::to_string(&ErrorInfo::from(&error)).unwrap();
        assert_eq!(recorded, r#"{"kind":"unsupported"}"#);
    }
}

#[test]
fn a_variable_the_launch_removes_or_that_is_not_text_is_refused() {
    let requires = requires("search", &["SEARCH_KEY"]);
    let unset = ["SEARCH_KEY".to_owned()];
    let set = parent(&[("SEARCH_KEY", MARKER)]);
    let error = required_env(&requires, &unset, set).unwrap_err();
    assert!(error.to_string().contains("the launch removes"), "{error}");
    let bytes = vec![("SEARCH_KEY".into(), OsStr::from_bytes(b"\xff").to_owned())];
    let error = required_env(&requires, &[], bytes).unwrap_err();
    assert!(error.to_string().contains("is not text"), "{error}");
}

#[test]
fn the_child_gets_what_is_named_and_nothing_else_and_no_value_is_printed() {
    let set = parent(&[("SEARCH_KEY", MARKER), ("OTHER_KEY", MARKER)]);
    let env = required_env(&requires("search", &["SEARCH_KEY"]), &[], set).unwrap();
    assert_eq!(env, [("SEARCH_KEY".to_owned(), MARKER.to_owned())]);

    // Of the test's own environment, cargo sets both: one is named, one is not.
    let env = required_env(
        &requires("search", &["CARGO_PKG_NAME"]),
        &[],
        std::env::vars_os(),
    )
    .unwrap();
    let argv = [
        "sh",
        "-c",
        r#"test "$CARGO_PKG_NAME" = caih && test -z "${CARGO_PKG_VERSION+set}""#,
    ]
    .map(String::from);
    let spec = Spec {
        argv: &argv,
        cwd: None,
        timeout: NO_LIMIT,
        env: &env,
        env_unset: &[],
        stdin_file: None,
    };
    assert!(proc::run(&spec).unwrap().success());

    let secret = [("SEARCH_KEY".to_owned(), MARKER.to_owned())];
    let said = format!(
        "{:?}",
        Spec {
            env: &secret,
            ..spec
        }
    );
    assert!(said.contains("SEARCH_KEY"), "{said}");
    assert!(!said.contains(MARKER), "{said}");
}

#[test]
fn path_is_checked_and_left_to_the_minimal_environment() {
    let requires = requires("search", &["PATH"]);
    let set = parent(&[("PATH", "/nowhere")]);
    assert_eq!(required_env(&requires, &[], set).unwrap(), []);
    assert!(required_env(&requires, &[], parent(&[])).is_err());
}

/// `std::env::vars` would panic here and print the value.
#[test]
fn a_variable_that_is_not_text_does_not_stop_a_run() {
    if std::env::var_os("CAIH_TEST_INNER").is_some() {
        let argv = ["true".to_owned()];
        let spec = Spec {
            argv: &argv,
            cwd: None,
            timeout: NO_LIMIT,
            env: &[],
            env_unset: &[],
            stdin_file: None,
        };
        assert!(proc::run(&spec).unwrap().success());
        return;
    }
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_variable_that_is_not_text_does_not_stop_a_run"])
        .env("CAIH_TEST_INNER", "1")
        .env("CAIH_TEST_BYTES", OsStr::from_bytes(b"\xff"))
        .status()
        .unwrap();
    assert!(status.success());
}
