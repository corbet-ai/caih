//! `caih`: harnesses, safe subprocess execution, structured error classification, and output
//! parsing.

pub mod cards;
pub mod error;
pub mod harness;
pub mod launch;
pub mod proc;
pub mod sessions;
pub mod time;

pub use cards::{
    BriefViaCard, CardLaunch, CardOrigin, CardOutput, Confinement, HarnessCard, RemoteTransport,
    SandboxProfile, card_launcher, default_launcher_config, embedded_cards, load_cards,
    load_launcher_dirs, missing_launchers, read_card, resolve_launcher, validate_card,
};
pub use error::{ErrorInfo, ErrorKind};
pub use harness::{Output, Parsed};
pub use launch::{LaunchError, LaunchRequest, LaunchResult, run_launch};
pub use proc::{
    HarnessOutcome, MissingEnv, Outcome, RequiresEnv, Spec, group_runs, minimal_env,
    minimal_env_unset, required_env,
};
pub use sessions::{Session, SessionRegistry, SessionState, append_record};
