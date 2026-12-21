//! A wait that is never woken still sees the child end. Its own test program: it takes the
//! handler of the child signal away from the whole process.

use std::time::Duration;

use caih::proc::{self, Spec};

#[test]
fn a_lost_child_signal_does_not_cost_the_budget() {
    let budget = Duration::from_secs(120);
    let run = |script: &str| {
        let argv = vec!["sh".to_string(), "-c".into(), script.into()];
        proc::run(&Spec {
            argv: &argv,
            cwd: None,
            timeout: budget,
            env: &[],
            env_unset: &[],
            stdin_file: None,
        })
        .unwrap()
    };
    // The first wait installs the handler; without it no wait is woken any more.
    run("exit 0");
    assert_ne!(
        unsafe { libc::signal(libc::SIGCHLD, libc::SIG_DFL) },
        libc::SIG_ERR
    );
    let outcome = run("sleep 0.2; exit 3");
    assert_eq!((outcome.code, outcome.timed_out), (Some(3), false));
    assert!(outcome.seconds < budget.as_secs_f64(), "{outcome:?}");
}
