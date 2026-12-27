//! Start one launch from its card (`caih run`).
//!
//! Everything a start needs is read from the card and the existing helpers: the launch's
//! `argv`, how the brief is passed, its timeout and output shape, and the card's
//! environment names. A refusal here means nothing was started; the command line maps it
//! to exit code 2 and prints the message, which names variables and fields, never values.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::cards::{BriefViaCard, HarnessCard};
use crate::error::{ErrorInfo, ErrorKind, classify_outcome};
use crate::harness::{Output, parse as parse_output};
use crate::proc::{HarnessOutcome, Spec, run_guarded};

/// What one run is asked to do. `cage` and `no_cage` must name exactly one place to run:
/// the cage program, or no cage at all.
#[derive(Debug, Clone)]
pub struct LaunchRequest {
    pub harness: String,
    pub launch: String,
    pub dir: PathBuf,
    pub brief: PathBuf,
    pub model: Option<String>,
    pub timeout_secs: Option<u64>,
    pub cage: Option<PathBuf>,
    pub no_cage: bool,
}

/// What a started run left behind. A field the harness did not report stays `None`.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchResult {
    pub harness: String,
    pub launch: String,
    /// The model that did the work: the one the harness reported, else the requested one
    /// where the launch took it from `--model`.
    pub model: Option<String>,
    pub session_id: Option<String>,
    /// The parsed answer; `None` when the run was interrupted before output was taken.
    pub answer: Option<String>,
    pub tokens_in: Option<u64>,
    pub tokens_out: Option<u64>,
    pub tokens_cached: Option<u64>,
    pub cost: Option<f64>,
    pub seconds: f64,
    /// The harness's own exit code.
    pub exit_code: Option<i32>,
    pub error: Option<ErrorInfo>,
    pub retry_after_secs: Option<u64>,
    pub reset_at_epoch: Option<u64>,
    pub timed_out: bool,
    pub interrupted_signal: Option<i32>,
    /// What the harness (or the cage) wrote on stderr when the run failed: the reason.
    pub stderr: Option<String>,
    /// The code `caih run` itself exits with.
    pub result_code: i32,
}

/// Nothing was started. The message names the harness, launch, variable or field at fault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchError(String);

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LaunchError {}

fn refused(message: impl Into<String>) -> LaunchError {
    LaunchError(message.into())
}

type Result<T> = std::result::Result<T, LaunchError>;

fn output_format(name: &str) -> Option<Output> {
    match name {
        "text" => Some(Output::Text),
        "claude-json" => Some(Output::ClaudeJson),
        "agy-json" => Some(Output::AgyJson),
        "opencode-json" => Some(Output::OpencodeJson),
        _ => None,
    }
}

/// The placeholder an argument still holds, if any: the name between `{` and `}`.
fn leftover_placeholder(arg: &str) -> Option<String> {
    let start = arg.find('{')?;
    let rest = &arg[start + 1..];
    let end = rest.find('}')?;
    let name = &rest[..end];
    let plain = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    plain.then(|| name.to_owned())
}

/// Fill `{model}` and `{brief_file}` in one argument. A placeholder with no value, and any
/// placeholder left over afterwards, refuses the run before anything starts.
fn fill_arg(arg: &str, model: Option<&str>, brief_file: Option<&str>) -> Result<String> {
    let mut out = arg.to_owned();
    if let Some(model) = model {
        out = out.replace("{model}", model);
    } else if out.contains("{model}") {
        return Err(refused(
            "the launch uses {model} in its arguments but no --model was given",
        ));
    }
    if let Some(path) = brief_file {
        out = out.replace("{brief_file}", path);
    }
    if let Some(name) = leftover_placeholder(&out) {
        return Err(refused(format!(
            "the launch uses {{{name}}} in its arguments, which caih run does not fill"
        )));
    }
    Ok(out)
}

/// The shorter of the card's timeout and a requested one; a longer request is refused.
fn effective_timeout(card_secs: u64, requested: Option<u64>) -> Result<Duration> {
    if card_secs == 0 {
        return Err(refused(
            "the launch declares timeout_secs 0, so no run can be started",
        ));
    }
    match requested {
        None => Ok(Duration::from_secs(card_secs)),
        Some(0) => Err(refused("--timeout must be at least 1 second")),
        Some(secs) if secs > card_secs => Err(refused(format!(
            "--timeout {secs} is longer than the launch's timeout_secs {card_secs}; refusing"
        ))),
        Some(secs) => Ok(Duration::from_secs(secs)),
    }
}

/// The card's `env_extra` entries found in the parent environment: only names, only when set
/// and not empty, never a name the launch removes (`env_unset`) and never `PATH`, which the
/// minimal environment already builds. This command hands its harness no servers, so the
/// server variables `required_env` collects are the empty set here.
fn extra_env(card: &HarnessCard, parent: &[(OsString, OsString)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for name in &card.env_extra {
        if name == "PATH" || card.env_unset.iter().any(|u| u == name) {
            continue;
        }
        if out.iter().any(|(seen, _)| seen == name) {
            continue;
        }
        let Some(value) = parent
            .iter()
            .find(|(key, _)| key == name.as_str())
            .map(|(_, value)| value)
            .filter(|value| !value.is_empty())
            .and_then(|value| value.to_str())
        else {
            continue;
        };
        out.push((name.clone(), value.to_owned()));
    }
    out
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Copy the brief into the work directory as `brief.md` for a `file-arg` launch, because a
/// cage shows nothing outside that directory. An identical file already there is kept; a
/// different one refuses the run untouched.
fn place_brief(brief: &Path, dest: &Path) -> Result<()> {
    if brief == dest {
        return Ok(());
    }
    match std::fs::symlink_metadata(dest) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            return Err(refused(format!(
                "{} already exists in the work directory and is not a regular file; refusing",
                dest.display()
            )));
        }
        Ok(_) => {
            let held = std::fs::read(dest)
                .map_err(|e| refused(format!("cannot read {}: {e}", dest.display())))?;
            let wanted = std::fs::read(brief)
                .map_err(|e| refused(format!("cannot read {}: {e}", brief.display())))?;
            if held != wanted {
                return Err(refused(format!(
                    "the work directory already holds a different {}; refusing to overwrite it",
                    dest.display()
                )));
            }
            return Ok(());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(refused(format!("cannot inspect {}: {e}", dest.display())));
        }
    }
    std::fs::copy(brief, dest)
        .map_err(|e| refused(format!("cannot copy the brief to {}: {e}", dest.display())))?;
    Ok(())
}

/// Start `request.harness` / `request.launch` from `cards` and read what it reports.
///
/// Refuses (with [`LaunchError`], nothing started) an unknown harness or launch, a remote
/// launch, a confined launch without a cage, a missing model or leftover placeholder, a
/// longer `--timeout`, a missing work directory or brief, a conflicting `brief.md` in the
/// directory, a cage that is not an absolute program path, and a harness program that
/// cannot be found or started.
pub fn run_launch(cards: &[HarnessCard], request: &LaunchRequest) -> Result<LaunchResult> {
    let card = cards
        .iter()
        .find(|c| c.harness == request.harness)
        .ok_or_else(|| {
            let known: Vec<&str> = cards.iter().map(|c| c.harness.as_str()).collect();
            refused(format!(
                "unknown harness {:?} (known: {})",
                request.harness,
                known.join(", ")
            ))
        })?;
    let launch = card
        .launches
        .iter()
        .find(|l| l.id == request.launch)
        .ok_or_else(|| {
            let known: Vec<&str> = card.launches.iter().map(|l| l.id.as_str()).collect();
            refused(format!(
                "unknown launch {:?} for harness {:?} (known: {})",
                request.launch,
                request.harness,
                if known.is_empty() {
                    "none".to_owned()
                } else {
                    known.join(", ")
                }
            ))
        })?;

    if launch.remote.is_some() {
        return Err(refused(format!(
            "launch {:?} of harness {:?} is remote; caih run refuses remote launches",
            launch.id, card.harness
        )));
    }

    match (&request.cage, request.no_cage) {
        (Some(_), true) => {
            return Err(refused(
                "give exactly one of --cage PROGRAM and --no-cage, not both",
            ));
        }
        (None, false) => {
            return Err(refused("give one of --cage PROGRAM and --no-cage"));
        }
        _ => {}
    }
    if let Some(cage) = &request.cage {
        if !cage.is_absolute() {
            return Err(refused(format!(
                "--cage needs an absolute path to a program: {}",
                cage.display()
            )));
        }
        if !is_executable(cage) {
            return Err(refused(format!(
                "--cage program is not an executable file: {}",
                cage.display()
            )));
        }
    }
    if request.no_cage {
        let mut needs = Vec::new();
        if launch.confinement.is_some() {
            needs.push("confinement");
        }
        if launch.sandbox_profile.is_some() {
            needs.push("sandbox_profile");
        }
        if !needs.is_empty() {
            return Err(refused(format!(
                "launch {:?} of harness {:?} declares {}; it is refused with --no-cage",
                launch.id,
                card.harness,
                needs.join(" and ")
            )));
        }
    }

    let timeout = effective_timeout(launch.timeout_secs, request.timeout_secs)?;

    let model = request.model.as_deref().filter(|m| !m.trim().is_empty());
    if request.model.is_some() && model.is_none() {
        return Err(refused("--model must not be empty"));
    }

    let dir = std::fs::canonicalize(&request.dir).map_err(|e| {
        refused(format!(
            "the work directory {} does not exist or cannot be read: {e}",
            request.dir.display()
        ))
    })?;
    if !dir.is_dir() {
        return Err(refused(format!(
            "the work directory is not a directory: {}",
            request.dir.display()
        )));
    }

    let brief = std::fs::canonicalize(&request.brief).map_err(|e| {
        refused(format!(
            "the brief {} does not exist or cannot be read: {e}",
            request.brief.display()
        ))
    })?;
    if !brief.is_file() {
        return Err(refused(format!(
            "the brief is not a regular file: {}",
            request.brief.display()
        )));
    }

    let format = output_format(&launch.output).ok_or_else(|| {
        refused(format!(
            "launch {:?} of harness {:?} declares unknown output {:?}",
            launch.id, card.harness, launch.output
        ))
    })?;

    let brief_file = match launch.brief_via {
        BriefViaCard::FileArg => Some(dir.join("brief.md")),
        BriefViaCard::Stdin => None,
    };
    let brief_file_text = brief_file
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned());
    let filled: Vec<String> = launch
        .argv
        .iter()
        .map(|arg| fill_arg(arg, model, brief_file_text.as_deref()))
        .collect::<Result<_>>()?;
    if filled.is_empty() {
        return Err(refused(format!(
            "launch {:?} of harness {:?} declares no arguments to start",
            launch.id, card.harness
        )));
    }
    let model_from_arg = launch.argv.iter().any(|arg| arg.contains("{model}"));

    if let Some(dest) = &brief_file {
        place_brief(&brief, dest)?;
    }

    let harness_argv: Vec<String> = match &request.cage {
        // The cage finds the harness by name and its own settings file; the card's argv
        // goes through unchanged after placeholder filling.
        Some(_) => filled,
        None => {
            let mut argv = filled;
            let program = argv[0].clone();
            if !program.contains('/') {
                let dirs = match crate::cards::default_launcher_config() {
                    Some(path) => crate::cards::load_launcher_dirs(&path).map_err(|_| {
                        refused(format!(
                            "cannot read the launcher config at {}",
                            path.display()
                        ))
                    })?,
                    None => Default::default(),
                };
                let resolved =
                    crate::cards::resolve_launcher(&program, &dirs, None).ok_or_else(|| {
                        refused(format!("harness program {program:?} was not found on PATH"))
                    })?;
                argv[0] = resolved.to_string_lossy().into_owned();
            }
            argv
        }
    };

    let stdin_file = match launch.brief_via {
        BriefViaCard::Stdin => Some(brief.clone()),
        BriefViaCard::FileArg => None,
    };

    let final_argv: Vec<String> = match &request.cage {
        Some(cage) => {
            let mut argv = vec![
                cage.to_string_lossy().into_owned(),
                dir.to_string_lossy().into_owned(),
            ];
            argv.extend(harness_argv);
            argv
        }
        None => harness_argv,
    };

    let parent: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let env = extra_env(card, &parent);
    let spec = Spec {
        argv: &final_argv,
        cwd: Some(&dir),
        timeout,
        env: &env,
        env_unset: &card.env_unset,
        stdin_file: stdin_file.as_deref(),
    };

    let outcome = run_guarded(&spec).map_err(|e| {
        refused(format!(
            "cannot start {}: {e:#}",
            Path::new(&final_argv[0]).display()
        ))
    })?;

    let requested = if model_from_arg { model } else { None };
    let mut result = LaunchResult {
        harness: card.harness.clone(),
        launch: launch.id.clone(),
        model: requested.map(str::to_owned),
        session_id: None,
        answer: None,
        tokens_in: None,
        tokens_out: None,
        tokens_cached: None,
        cost: None,
        seconds: 0.0,
        exit_code: None,
        error: None,
        retry_after_secs: None,
        reset_at_epoch: None,
        timed_out: false,
        interrupted_signal: None,
        stderr: None,
        result_code: 1,
    };

    match outcome {
        HarnessOutcome::Interrupted { signal, seconds } => {
            result.seconds = seconds;
            result.interrupted_signal = Some(signal);
            result.error = Some(ErrorInfo::new(ErrorKind::KilledBySignal));
            result.result_code = 128 + signal;
        }
        HarnessOutcome::Completed(out) => {
            let parsed = parse_output(format, &out.stdout);
            result.session_id = parsed.session_id.clone();
            result.model = parsed.model.clone().or_else(|| result.model.clone());
            result.answer = Some(parsed.response.clone());
            result.tokens_in = parsed.tokens_in;
            result.tokens_out = parsed.tokens_out;
            result.tokens_cached = parsed.tokens_cached;
            result.cost = parsed.cost;
            result.seconds = out.seconds;
            result.exit_code = out.code;
            result.reset_at_epoch = parsed.reset_at_epoch;
            result.retry_after_secs = parsed
                .retry_after_secs
                .or_else(|| parsed.error.and_then(|e| e.retry_after_secs));
            result.timed_out = out.timed_out;
            result.error = classify_outcome(&out, parsed.error);
            if result.retry_after_secs.is_none() {
                result.retry_after_secs = result.error.and_then(|e| e.retry_after_secs);
            }
            result.result_code = if out.timed_out {
                124
            } else if out.code == Some(0) && result.error.is_none() {
                0
            } else {
                1
            };
            if result.result_code != 0 && !out.stderr.trim().is_empty() {
                result.stderr = Some(out.stderr);
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString as Os;

    fn parent(pairs: &[(&str, &str)]) -> Vec<(Os, Os)> {
        pairs
            .iter()
            .map(|(k, v)| (Os::from(k), Os::from(v)))
            .collect()
    }

    /// A card with the given environment names; everything else is filler.
    fn card(env_extra: &[&str], env_unset: &[&str]) -> HarnessCard {
        let text = format!(
            r#"
harness = "fake"
binary = "fake"
version = "1"
headless = "fake"
model_flag = "--model"
list_models = "none"
permissions_flag = "none"
environment = []
login = "none"
quota_reading = "none"
notes = "none"
env_extra = [{extra}]
env_unset = [{unset}]

[output]
flag = "text"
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
binary = "unverified"
version = "unverified"
headless = "unverified"
model_flag = "unverified"
list_models = "unverified"
permissions_flag = "unverified"
environment = "unverified"
login = "unverified"
quota_reading = "unverified"
notes = "unverified"

[origin.output]
flag = "unverified"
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
            extra = env_extra
                .iter()
                .map(|n| format!("\"{n}\""))
                .collect::<Vec<_>>()
                .join(", "),
            unset = env_unset
                .iter()
                .map(|n| format!("\"{n}\""))
                .collect::<Vec<_>>()
                .join(", "),
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("fake.toml"), text).unwrap();
        crate::load_cards(dir.path()).unwrap()[0].clone()
    }

    #[test]
    fn placeholders_are_filled_and_leftovers_refused() {
        assert_eq!(
            fill_arg(
                "run {model} in {brief_file}",
                Some("m1"),
                Some("/w/brief.md")
            )
            .unwrap(),
            "run m1 in /w/brief.md"
        );
        // No --model for a {model} argument.
        let err = fill_arg("--model {model}", None, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("--model"), "{err}");
        // A placeholder this command does not fill is refused by name.
        let err = fill_arg("ssh {host}", Some("m"), None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("{host}"), "{err}");
        // Plain arguments, braces and all, pass through.
        assert_eq!(fill_arg("Bash(ls:*)", None, None).unwrap(), "Bash(ls:*)");
    }

    #[test]
    fn a_shorter_timeout_wins_and_a_longer_one_is_refused() {
        assert_eq!(
            effective_timeout(1800, None).unwrap(),
            Duration::from_secs(1800)
        );
        assert_eq!(
            effective_timeout(1800, Some(60)).unwrap(),
            Duration::from_secs(60)
        );
        assert_eq!(
            effective_timeout(1800, Some(1800)).unwrap(),
            Duration::from_secs(1800)
        );
        let err = effective_timeout(1800, Some(1801)).unwrap_err().to_string();
        assert!(err.contains("longer"), "{err}");
        assert!(effective_timeout(1800, Some(0)).is_err());
    }

    #[test]
    fn env_extra_is_passed_when_set_and_unset_wins() {
        let card = card(&["FAKE_EXTRA", "FAKE_GONE", "PATH"], &["FAKE_UNSET"]);
        let card = {
            let mut c = card.clone();
            c.env_extra.push("FAKE_UNSET".to_owned());
            c
        };
        let env = extra_env(
            &card,
            &parent(&[
                ("FAKE_EXTRA", "yes"),
                ("FAKE_UNSET", "yes"),
                ("PATH", "/bin"),
            ]),
        );
        assert_eq!(env, vec![("FAKE_EXTRA".to_owned(), "yes".to_owned())]);
        // An empty value is not passed.
        let env = extra_env(&card, &parent(&[("FAKE_EXTRA", "")]));
        assert!(env.is_empty(), "{env:?}");
    }
}
