//! The wait for a child does not hang on the signal for ended children. A test program of its
//! own: it changes what the whole process does with that signal.

use std::time::Duration;

use caih::proc::{self, Spec};

#[test]
fn an_ignored_child_signal_loses_no_exit_status() {
    let budget = Duration::from_secs(120);
    let argv = vec!["sh".to_string(), "-c".into(), "sleep 0.2; exit 3".into()];
    // What a parent that ignores the signal hands down.
    assert_ne!(
        unsafe { libc::signal(libc::SIGCHLD, libc::SIG_IGN) },
        libc::SIG_ERR
    );
    let outcome = proc::run(&Spec {
        argv: &argv,
        cwd: None,
        timeout: budget,
        env: &[],
        env_unset: &[],
        stdin_file: None,
    })
    .unwrap();
    assert_eq!((outcome.code, outcome.timed_out), (Some(3), false));
    assert!(outcome.seconds < budget.as_secs_f64(), "{outcome:?}");
}
