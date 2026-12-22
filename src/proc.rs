//! Run a command with a minimal environment, sanitized `PATH`, optional stdin file (so briefs
//! never enter argv), and a process-group timeout kill.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::File;
use std::io::{PipeReader, PipeWriter, Read};
use std::os::fd::AsRawFd;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use wait_timeout::ChildExt;

/// Environment variables inherited by child processes. Everything else (API keys, tokens,
/// cookies, proxy overrides) is dropped via `env_clear()`.
pub const ALLOWED_ENV: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "TZ",
    "TERM",
    "TMPDIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "XDG_RUNTIME_DIR",
    "RUSTUP_HOME",
    "CARGO_HOME",
];

/// What a finished (or killed) command left behind.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub seconds: f64,
}

impl Outcome {
    pub fn success(&self) -> bool {
        !self.timed_out && self.code == Some(0)
    }
}

/// Outcome of running an admitted harness with signal forwarding and process-group tracking.
#[derive(Debug, Clone)]
pub enum HarnessOutcome {
    Completed(Outcome),
    Interrupted { signal: i32, seconds: f64 },
}

/// Settings of one run.
#[derive(Clone)]
pub struct Spec<'a> {
    pub argv: &'a [String],
    pub cwd: Option<&'a Path>,
    pub timeout: Duration,
    /// Extra environment entries passed explicitly (added on top of the minimal allowlist).
    pub env: &'a [(String, String)],
    /// Environment names removed from the child environment (e.g. CLAUDE_CONFIG_DIR).
    pub env_unset: &'a [String],
    /// Optional file attached directly to the child's stdin (otherwise stdin is `/dev/null`).
    pub stdin_file: Option<&'a Path>,
}

/// Names only: a value passed to a child never reaches a log through this.
impl fmt::Debug for Spec<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.env.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("Spec")
            .field("argv", &self.argv)
            .field("cwd", &self.cwd)
            .field("timeout", &self.timeout)
            .field("env", &names)
            .field("env_unset", &self.env_unset)
            .field("stdin_file", &self.stdin_file)
            .finish()
    }
}

/// The variables that the servers handed to a harness need, by server id: the `requires_env` of
/// what `cait render` writes.
pub type RequiresEnv = BTreeMap<String, Vec<String>>;

/// A variable that a server needs and the harness would not get. It holds names, never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingEnv {
    pub server: String,
    pub variable: String,
    why: &'static str,
}

impl fmt::Display for MissingEnv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            server,
            variable,
            why,
        } = self;
        write!(
            f,
            "server {server:?} needs the variable {variable:?}, which {why}"
        )
    }
}

impl std::error::Error for MissingEnv {}

/// The entries to add to [`Spec::env`] so that a harness can hand its servers what they need:
/// every variable `requires` names, with its value in `parent` (the launcher's own environment,
/// `std::env::vars_os()`), and no other.
///
/// Refused when one is not set, is empty, is not text, or is in `unset` (what the launch removes,
/// as given in [`Spec::env_unset`]). A launcher that gets this error starts nothing and exits 2.
pub fn required_env<I>(
    requires: &RequiresEnv,
    unset: &[String],
    parent: I,
) -> std::result::Result<Vec<(String, String)>, MissingEnv>
where
    I: IntoIterator<Item = (OsString, OsString)>,
{
    let parent: HashMap<OsString, OsString> = parent.into_iter().collect();
    let mut needed = BTreeMap::new();
    for (server, names) in requires {
        for name in names {
            let missing = |why| MissingEnv {
                server: server.clone(),
                variable: name.clone(),
                why,
            };
            if unset.contains(name) {
                return Err(missing("the launch removes"));
            }
            let value = parent
                .get(OsStr::new(name))
                .filter(|value| !value.is_empty())
                .ok_or_else(|| missing("is not set or is empty"))?;
            let value = value.to_str().ok_or_else(|| missing("is not text"))?;
            // Every child gets a `PATH` already; the raw one would replace it, `CAI_PATH` and all.
            if name != "PATH" {
                needed.insert(name.clone(), value.to_owned());
            }
        }
    }
    Ok(needed.into_iter().collect())
}

/// Build a safe `PATH` by combining optional `extra` (`CAI_PATH`) in front of `old` (`PATH`).
/// Splits on `:`, drops EVERY empty component and every non-absolute path (so `.`, leading `:`,
/// trailing `:`, and interior `::` can never enter `PATH`), and deduplicates while preserving order.
pub fn sanitize_path(extra: Option<&str>, old: Option<&str>) -> Option<String> {
    let mut seen = HashSet::new();
    let mut parts = Vec::new();
    for raw in [extra, old].into_iter().flatten() {
        for item in raw.split(':') {
            let trimmed = item.trim();
            if trimmed.is_empty() || !trimmed.starts_with('/') {
                continue;
            }
            if seen.insert(trimmed) {
                parts.push(trimmed);
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join(":"))
}

/// Compute the minimal environment for a child process from a list of parent `(key, value)` pairs
/// plus explicit `extra` overrides.
pub fn minimal_env<I>(parent: I, extra: &[(String, String)]) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (String, String)>,
{
    minimal_env_unset(parent, &[], extra)
}

/// Like [`minimal_env`], also removing every name in `unset`.
pub fn minimal_env_unset<I>(
    parent: I,
    unset: &[String],
    extra: &[(String, String)],
) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (String, String)>,
{
    let mut cai_path: Option<String> = None;
    let mut old_path: Option<String> = None;
    let mut out: Vec<(String, String)> = Vec::new();

    for (k, v) in parent {
        if k == "CAI_PATH" {
            cai_path = Some(v);
        } else if k == "PATH" {
            old_path = Some(v);
        } else if ALLOWED_ENV.contains(&k.as_str()) && !unset.iter().any(|u| u == &k) {
            out.push((k, v));
        }
    }

    if let Some(p) = sanitize_path(cai_path.as_deref(), old_path.as_deref()) {
        out.push(("PATH".into(), p));
    }

    for (k, v) in extra {
        if unset.iter().any(|u| u == k) {
            continue;
        }
        if k == "PATH" {
            if let Some(p) = sanitize_path(Some(v), None) {
                out.retain(|(ek, _)| ek != "PATH");
                out.push(("PATH".into(), p));
            }
            continue;
        }
        out.retain(|(ek, _)| ek != k);
        out.push((k.clone(), v.clone()));
    }
    out
}

static RECEIVED_SIGNAL: AtomicI32 = AtomicI32::new(0);
static ACTIVE_HARNESS_PGID: AtomicI32 = AtomicI32::new(0);

struct SignalState {
    active: usize,
    prev_sigint: Option<libc::sigaction>,
    prev_sigterm: Option<libc::sigaction>,
}

impl SignalState {
    const fn new() -> Self {
        Self {
            active: 0,
            prev_sigint: None,
            prev_sigterm: None,
        }
    }
}

static SIGNAL_STATE: Mutex<SignalState> = Mutex::new(SignalState::new());

extern "C" fn handle_termination_signal(sig: libc::c_int) {
    let _ = RECEIVED_SIGNAL.compare_exchange(0, sig, Ordering::SeqCst, Ordering::SeqCst);
    let pgid = ACTIVE_HARNESS_PGID.load(Ordering::SeqCst);
    if pgid > 1 {
        unsafe {
            libc::kill(-pgid, sig);
        }
    }
}

/// RAII guard keeping the SIGINT/SIGTERM handlers installed. Held across BOTH the harness
/// and the gate (`run_harness` + `grade_command_with_guard`): a signal during the gate is
/// caught here, forwarded to the gate's process group, and surfaces as
/// `HarnessOutcome::Interrupted` instead of killing `cai` with no journal line.
pub struct SignalGuard;

impl SignalGuard {
    /// Install (reference-counted) the termination handlers; pair with [`SignalGuard::take_signal`]
    /// polling or [`run`] under [`SignalGuard::keep_across`].
    pub fn install() -> Result<Self> {
        let mut state = SIGNAL_STATE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.active == 0 {
            RECEIVED_SIGNAL.store(0, Ordering::SeqCst);
            let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
            action.sa_sigaction = handle_termination_signal as *const () as usize;
            action.sa_flags = 0;
            unsafe {
                libc::sigemptyset(&mut action.sa_mask);
            }
            let mut prev_int: libc::sigaction = unsafe { std::mem::zeroed() };
            if unsafe { libc::sigaction(libc::SIGINT, &action, &mut prev_int) } != 0 {
                return Err(std::io::Error::last_os_error())
                    .context("cannot install SIGINT handler");
            }
            let mut prev_term: libc::sigaction = unsafe { std::mem::zeroed() };
            if unsafe { libc::sigaction(libc::SIGTERM, &action, &mut prev_term) } != 0 {
                let err = std::io::Error::last_os_error();
                unsafe {
                    libc::sigaction(libc::SIGINT, &prev_int, std::ptr::null_mut());
                }
                return Err(err).context("cannot install SIGTERM handler");
            }
            state.prev_sigint = Some(prev_int);
            state.prev_sigterm = Some(prev_term);
        }
        state.active += 1;
        Ok(Self)
    }
}

/// Signal pending for the currently running child, if any (0 = none). The handler both
/// records it and forwards it to the active child process group.
pub fn pending_signal() -> i32 {
    RECEIVED_SIGNAL.load(Ordering::SeqCst)
}

impl SignalGuard {
    /// Take the pending signal (and clear it), for callers holding a guard across a phase
    /// (harness then gate) that poll between phases.
    pub fn take_signal() -> i32 {
        RECEIVED_SIGNAL.swap(0, Ordering::SeqCst)
    }
}

impl Drop for SignalGuard {
    fn drop(&mut self) {
        let mut state = SIGNAL_STATE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.active = state.active.saturating_sub(1);
        if state.active == 0 {
            if let Some(prev) = state.prev_sigint.take() {
                unsafe {
                    libc::sigaction(libc::SIGINT, &prev, std::ptr::null_mut());
                }
            }
            if let Some(prev) = state.prev_sigterm.take() {
                unsafe {
                    libc::sigaction(libc::SIGTERM, &prev, std::ptr::null_mut());
                }
            }
            RECEIVED_SIGNAL.store(0, Ordering::SeqCst);
        }
    }
}

struct ActivePgidGuard {
    pgid: i32,
}

impl ActivePgidGuard {
    fn new(pgid: u32) -> Self {
        let raw = i32::try_from(pgid).unwrap_or(0);
        if raw > 1 {
            ACTIVE_HARNESS_PGID.store(raw, Ordering::SeqCst);
        }
        Self { pgid: raw }
    }
}

impl Drop for ActivePgidGuard {
    fn drop(&mut self) {
        if self.pgid > 1 {
            let _ = ACTIVE_HARNESS_PGID.compare_exchange(
                self.pgid,
                0,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
        }
    }
}

fn spawn_command(spec: &Spec) -> Result<Child> {
    let Some((program, args)) = spec.argv.split_first() else {
        bail!("empty command");
    };
    let stdin = match spec.stdin_file {
        Some(path) => {
            let f = File::open(path)
                .with_context(|| format!("cannot open stdin file {}", path.display()))?;
            Stdio::from(f)
        }
        None => Stdio::null(),
    };

    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear();
    // Not `std::env::vars`: it panics on a variable that is not text, and prints its value.
    let parent = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)));
    let child_env = minimal_env_unset(parent, spec.env_unset, spec.env);
    cmd.envs(child_env);

    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    #[cfg(target_os = "linux")]
    {
        let parent_pid = unsafe { libc::getpid() };
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut cmd, move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() != parent_pid {
                    libc::_exit(128 + libc::SIGKILL);
                }
                Ok(())
            });
        }
    }
    if let Some(dir) = spec.cwd {
        cmd.current_dir(dir);
    }

    cmd.spawn()
        .with_context(|| format!("cannot start {program}"))
}

/// Run `spec` with a cleared environment (allowlist + sanitized `PATH` + `spec.env`).
///
/// The run is over when the child is: what it left in its process group is ended with it, and
/// no output is waited for from a process that left the group.
pub fn run(spec: &Spec) -> Result<Outcome> {
    let start = Instant::now();
    let stop = Stop::new()?;
    let mut child = spawn_command(spec)?;
    let readers = Readers::start(&mut child, stop);
    let ended = match wait_within(&mut child, spec.timeout)? {
        Some(status) => {
            // What the child left running in its group ends with it.
            ensure_group_dead(child.id(), Duration::ZERO);
            Some(status)
        }
        None => end_at_deadline(&mut child)?,
    };
    let (code, timed_out) = (ended.and_then(|status| status.code()), ended.is_none());
    let (stdout, stderr) = readers.take();
    Ok(Outcome {
        code,
        stdout,
        stderr,
        timed_out,
        seconds: start.elapsed().as_secs_f64(),
    })
}

/// Run an admitted harness in its own process group with parent-death signal (on Linux), calling
/// `on_spawn(pgid)` immediately after spawn so the caller can record `pgid` in the reservation,
/// forwarding `SIGINT` and `SIGTERM` to the harness's process group and waiting for it, and
/// preserving the process-group timeout kill.
pub fn run_harness<F>(spec: &Spec, on_spawn: F) -> Result<HarnessOutcome>
where
    F: FnOnce(u32) -> Result<()>,
{
    run_interruptible(spec, on_spawn)
}

/// Like [`run`], but guarded by `SignalGuard` and `ActivePgidGuard`: `SIGINT`/`SIGTERM` is
/// forwarded immediately to the child's process group, kills the group within a short grace
/// window if it ignores the signal, and returns `HarnessOutcome::Interrupted` instead of
/// hanging until `spec.timeout`. Used for gates and interruptible transport steps.
pub fn run_guarded(spec: &Spec) -> Result<HarnessOutcome> {
    run_interruptible(spec, |_| Ok(()))
}

fn run_interruptible<F>(spec: &Spec, on_spawn: F) -> Result<HarnessOutcome>
where
    F: FnOnce(u32) -> Result<()>,
{
    let _sig_guard = SignalGuard::install()?;
    let early_sig = RECEIVED_SIGNAL.load(Ordering::SeqCst);
    if early_sig != 0 {
        return Ok(HarnessOutcome::Interrupted {
            signal: early_sig,
            seconds: 0.0,
        });
    }

    let start = Instant::now();
    let stop = Stop::new()?;
    let mut child = spawn_command(spec)?;
    let pid = child.id();
    let _pgid_guard = ActivePgidGuard::new(pid);

    if let Err(err) = on_spawn(pid) {
        kill_group(pid);
        let _ = child.wait();
        wait_group_dead(pid, Duration::from_millis(500));
        return Err(err);
    }

    let readers = Readers::start(&mut child, stop);

    // Start the timeout budget after `on_spawn` finishes so lock contention while attaching
    // the harness pgid never steals the child's execution budget.
    let deadline = Instant::now() + spec.timeout;
    let mut forwarded_sig: Option<i32> = None;
    let mut sig_deadline: Option<Instant> = None;

    let finish_exited =
        |status: ExitStatus, forwarded_sig: &mut Option<i32>, readers: Readers| -> HarnessOutcome {
            let final_sig = RECEIVED_SIGNAL.load(Ordering::SeqCst);
            if final_sig != 0 && forwarded_sig.is_none() {
                *forwarded_sig = Some(final_sig);
                send_signal_to_group(pid, final_sig);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if let Some(sig) = *forwarded_sig {
                ensure_group_dead(pid, remaining.min(Duration::from_secs(1)));
                readers.take();
                return HarnessOutcome::Interrupted {
                    signal: sig,
                    seconds: start.elapsed().as_secs_f64(),
                };
            }
            ensure_group_dead(pid, Duration::ZERO);
            let (stdout, stderr) = readers.take();
            HarnessOutcome::Completed(Outcome {
                code: status.code(),
                stdout,
                stderr,
                timed_out: false,
                seconds: start.elapsed().as_secs_f64(),
            })
        };

    loop {
        let sig = RECEIVED_SIGNAL.load(Ordering::SeqCst);
        if sig != 0 && forwarded_sig.is_none() {
            forwarded_sig = Some(sig);
            sig_deadline = Some(deadline.min(Instant::now() + Duration::from_secs(2)));
            send_signal_to_group(pid, sig);
        }

        // If the child has already exited and no signal was raised, reap it before checking
        // the deadline so a completed run is never misreported as timed_out.
        if forwarded_sig.is_none()
            && RECEIVED_SIGNAL.load(Ordering::SeqCst) == 0
            && let Some(status) = child.try_wait()?
        {
            return Ok(finish_exited(status, &mut forwarded_sig, readers));
        }

        let now = Instant::now();
        let eff_deadline = sig_deadline.unwrap_or(deadline);
        if now >= eff_deadline {
            let ended = end_at_deadline(&mut child)?;
            let (stdout, stderr) = readers.take();
            let seconds = start.elapsed().as_secs_f64();
            if let Some(sig) = forwarded_sig {
                return Ok(HarnessOutcome::Interrupted {
                    signal: sig,
                    seconds,
                });
            }
            return Ok(HarnessOutcome::Completed(Outcome {
                code: ended.and_then(|status| status.code()),
                stdout,
                stderr,
                timed_out: ended.is_none(),
                seconds,
            }));
        }

        let slice = (eff_deadline - now).min(LOOK_EVERY);
        if let Some(status) = child.wait_timeout(slice)? {
            return Ok(finish_exited(status, &mut forwarded_sig, readers));
        }
    }
}

/// How long a child may have ended before the wait looks again without having been woken.
const LOOK_EVERY: Duration = Duration::from_millis(25);

/// Wait for the child for at most `budget`; `None`: it was still running at the last look. The
/// wait is woken by a signal; it also looks on its own, so that a signal that never arrives costs
/// [`LOOK_EVERY`] and not the whole budget.
fn wait_within(child: &mut Child, budget: Duration) -> std::io::Result<Option<ExitStatus>> {
    let start = Instant::now();
    loop {
        let left = budget.saturating_sub(start.elapsed());
        if let Some(status) = child.wait_timeout(left.min(LOOK_EVERY))? {
            return Ok(Some(status));
        }
        if left.is_zero() {
            return Ok(None);
        }
    }
}

/// The time budget is used up: end the child's process group and say how the child ended.
/// `None`: this call ended it. `Some`: it had ended by itself and the wait was late to see that,
/// which happens on a busy machine; such a child has not timed out and keeps its exit status.
fn end_at_deadline(child: &mut Child) -> std::io::Result<Option<ExitStatus>> {
    let pid = child.id();
    kill_group(pid);
    let status = child.wait()?;
    wait_group_dead(pid, Duration::from_millis(500));
    Ok((status.signal() != Some(libc::SIGKILL)).then_some(status))
}

/// The pipe whose closing tells the readers that the child's process group has been ended.
struct Stop {
    out: PipeReader,
    err: PipeReader,
    all: PipeWriter,
}

impl Stop {
    /// Made before the child is started, so that a failure here leaves nothing running.
    fn new() -> std::io::Result<Self> {
        let (out, all) = std::io::pipe()?;
        let err = out.try_clone()?;
        Ok(Self { out, err, all })
    }
}

/// The two threads that read a child's output.
struct Readers {
    out: thread::JoinHandle<String>,
    err: thread::JoinHandle<String>,
    all: PipeWriter,
}

impl Readers {
    fn start(child: &mut Child, stop: Stop) -> Self {
        Self {
            out: drain(child.stdout.take(), stop.out),
            err: drain(child.stderr.take(), stop.err),
            all: stop.all,
        }
    }

    /// Call when the child's group has been ended. Everything the group wrote is read or lies
    /// in the pipes; it is taken without waiting for the pipes to close, because a process that
    /// left the group (`setsid`) can hold one open for as long as it runs.
    fn take(self) -> (String, String) {
        drop(self.all);
        (
            self.out.join().unwrap_or_default(),
            self.err.join().unwrap_or_default(),
        )
    }
}

fn drain<R: Read + AsRawFd + Send + 'static>(
    pipe: Option<R>,
    stop: PipeReader,
) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = pipe {
            read_until_stopped(pipe, &stop, &mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    })
}

/// No less than an unprivileged process can make a pipe hold.
const PIPE_HOLDS: usize = 1 << 20;

/// Read `pipe` into `buf` until it closes, or until `stop` closes and what the pipe then holds
/// has been taken.
fn read_until_stopped<R: Read + AsRawFd>(mut pipe: R, stop: &PipeReader, buf: &mut Vec<u8>) {
    let mut chunk = [0u8; 8192];
    let mut end = usize::MAX;
    while buf.len() < end {
        if end == usize::MAX {
            let watch = |fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let mut fds = [watch(pipe.as_raw_fd()), watch(stop.as_raw_fd())];
            if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return;
            }
            if fds[1].revents != 0 {
                // Stopped: from here on nothing is waited for, and the bound holds against a
                // process outside the group that goes on writing.
                if !set_nonblocking(pipe.as_raw_fd()) {
                    return;
                }
                end = buf.len() + PIPE_HOLDS;
                continue;
            }
        }
        match pipe.read(&mut chunk) {
            Ok(0) => return,
            Ok(read) => buf.extend_from_slice(&chunk[..read]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

fn set_nonblocking(fd: std::os::fd::RawFd) -> bool {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        flags >= 0 && libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
    }
}

fn send_signal_to_group(pid: u32, sig: i32) {
    if pid <= 1 || pid > i32::MAX as u32 {
        return;
    }
    unsafe {
        libc::kill(-(pid as libc::pid_t), sig);
    }
}

fn kill_group(pid: u32) {
    if pid <= 1 || pid > i32::MAX as u32 {
        return;
    }
    use nix::sys::signal::{Signal, killpg};
    use nix::unistd::Pid;
    let _ = killpg(Pid::from_raw(pid as i32), Signal::SIGKILL);
}

/// Whether `kill(-pgid, 0)` reaches a process of the group. It also reaches one that has ended
/// and was not collected.
fn group_exists(pgid: u32) -> bool {
    if pgid <= 1 || pgid > i32::MAX as u32 {
        return false;
    }
    let rc = unsafe { libc::kill(-(pgid as libc::pid_t), 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// Whether a process of process group `pgid` still runs. `kill(-pgid, 0)` also reaches one
/// that has ended and was not collected, and where nobody collects orphans such processes stay
/// for ever, so the process table is asked too. `true` where it cannot tell; `false` for a
/// `pgid` that names no group of its own (0, 1, beyond `pid_t`).
pub fn group_runs(pgid: u32) -> bool {
    group_exists(pgid) && !only_ended_processes(pgid, list_processes, read_small_file)
}

/// How often the process table is listed before a group that keeps changing counts as running.
const LISTINGS: usize = 50;

fn list_processes() -> std::io::Result<Vec<u32>> {
    let mut pids = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        if let Some(pid) = entry?
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        {
            pids.push(pid);
        }
    }
    Ok(pids)
}

fn read_small_file(path: &Path) -> std::io::Result<Vec<u8>> {
    std::fs::read(path)
}

/// Whether the process table shows members of group `pgid` and none of them runs. `false`
/// where it cannot tell.
///
/// One listing does not show the group at one moment: a member may start another and end while
/// the table is read. So it is listed again, and the processes not yet seen are looked at,
/// until a listing brings neither a member nor a process that was gone before it was read.
fn only_ended_processes(
    pgid: u32,
    mut list: impl FnMut() -> std::io::Result<Vec<u32>>,
    read: impl Fn(&Path) -> std::io::Result<Vec<u8>>,
) -> bool {
    let mut seen = HashSet::new();
    let mut members = false;
    for _ in 0..LISTINGS {
        let Ok(pids) = list() else {
            return false;
        };
        let mut settled = true;
        for pid in pids {
            if !seen.insert(pid) {
                continue;
            }
            let process = Path::new("/proc").join(pid.to_string());
            match read_stat(&process.join("stat"), &read) {
                Stat::Gone => settled = false,
                Stat::Unknown => return false,
                Stat::Of { group, .. } if group != pgid => {}
                Stat::Of { running: true, .. } => return false,
                Stat::Of { .. } => {
                    if has_running_thread(&process) {
                        return false;
                    }
                    members = true;
                    settled = false;
                }
            }
        }
        if settled {
            return members;
        }
    }
    false
}

/// A process whose first thread has ended reads as ended while its other threads run.
fn has_running_thread(process: &Path) -> bool {
    let threads = match std::fs::read_dir(process.join("task")) {
        Ok(threads) => threads,
        // Gone, or not to be told.
        Err(e) => return e.kind() != std::io::ErrorKind::NotFound,
    };
    threads.flatten().any(|thread| {
        matches!(
            read_stat(&thread.path().join("stat"), &read_small_file),
            Stat::Of { running: true, .. } | Stat::Unknown
        )
    })
}

/// What a `stat` file of the process table says.
enum Stat {
    Of {
        running: bool,
        group: u32,
    },
    /// The process is no longer there.
    Gone,
    /// It is there, or may be, and cannot be read.
    Unknown,
}

fn read_stat(path: &Path, read: &impl Fn(&Path) -> std::io::Result<Vec<u8>>) -> Stat {
    let bytes = match read(path) {
        Ok(bytes) => bytes,
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                || e.raw_os_error() == Some(libc::ESRCH) =>
        {
            return Stat::Gone;
        }
        Err(_) => return Stat::Unknown,
    };
    // The command name may hold spaces and parentheses, and bytes that are no text where the
    // kernel cut it; the fields follow its last parenthesis.
    let text = String::from_utf8_lossy(&bytes);
    let fields = text.rsplit_once(')').map(|(_, after)| {
        let mut fields = after.split_ascii_whitespace();
        (fields.next(), fields.nth(1).and_then(|g| g.parse().ok()))
    });
    match fields {
        Some((Some(state), Some(group))) => Stat::Of {
            running: !matches!(state, "Z" | "X" | "x"),
            group,
        },
        _ => Stat::Unknown,
    }
}

fn wait_group_dead(pgid: u32, max_wait: Duration) {
    let deadline = Instant::now() + max_wait;
    while group_runs(pgid) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
}

/// Give the group `grace` to end by itself, then end it.
fn ensure_group_dead(pgid: u32, grace: Duration) {
    if !group_exists(pgid) {
        return;
    }
    if !grace.is_zero() {
        wait_group_dead(pgid, grace);
    }
    // Sent whatever the table said: it does nothing to an ended process, and a scan of the
    // table can miss a process that started while it ran.
    if group_exists(pgid) {
        kill_group(pgid);
        wait_group_dead(pgid, Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// The budget of a test that is not about time: it cannot run out, however busy the machine.
    const NO_LIMIT: Duration = Duration::from_secs(u32::MAX as u64);

    fn spec(argv: &[String], timeout: Duration) -> Spec<'_> {
        Spec {
            argv,
            cwd: None,
            timeout,
            env: &[],
            env_unset: &[],
            stdin_file: None,
        }
    }

    /// Block until the child has ended and leave it unreaped, for the code under test to find.
    fn wait_until_ended(pid: u32) {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let flags = libc::WEXITED | libc::WNOWAIT;
        while unsafe { libc::waitid(libc::P_PID, pid, &mut info, flags) } != 0 {
            let error = std::io::Error::last_os_error();
            assert_eq!(error.kind(), std::io::ErrorKind::Interrupted, "{error}");
        }
    }

    fn sh(script: &str, timeout: Duration) -> Outcome {
        let argv = vec!["sh".to_string(), "-c".into(), script.into()];
        run(&spec(&argv, timeout)).unwrap()
    }

    #[test]
    fn captures_output_and_exit_code() {
        let o = sh("echo out; echo err >&2; exit 3", NO_LIMIT);
        assert_eq!(o.code, Some(3));
        assert_eq!(o.stdout, "out\n");
        assert_eq!(o.stderr, "err\n");
        assert!(!o.success());
    }

    #[test]
    fn a_timeout_kills_the_command_and_its_children() {
        // The output pipes close only when the background child is gone too, so returning before
        // the sleeps would have ended says that both were killed.
        let o = sh("sleep 1000 & sleep 1000", Duration::from_secs(1));
        assert!(o.timed_out);
        assert_eq!(o.code, None);
        assert!(o.seconds < 1000.0);
    }

    #[test]
    fn a_missing_program_is_an_error() {
        let argv = vec!["cai-no-such-program".to_string()];
        let r = run(&Spec {
            argv: &argv,
            cwd: None,
            timeout: Duration::from_secs(1),
            env: &[],
            env_unset: &[],
            stdin_file: None,
        });
        assert!(r.is_err());
    }

    #[test]
    fn sanitize_path_removes_empty_and_relative_components() {
        assert_eq!(sanitize_path(None, None), None);
        assert_eq!(sanitize_path(Some(":::"), Some("")), None);
        assert_eq!(
            sanitize_path(Some(":/tools::rel:/tools:"), Some(":/usr/bin::.:/bin:")),
            Some("/tools:/usr/bin:/bin".into())
        );
    }

    #[test]
    fn minimal_env_drops_secrets_and_proxies() {
        let parent = vec![
            ("HOME".into(), "/home/u".into()),
            ("ANTHROPIC_API_KEY".into(), "sk-secret".into()),
            ("HTTP_PROXY".into(), "http://evil".into()),
            ("CAI_PATH".into(), "/opt/bin::.".into()),
            ("PATH".into(), ":/usr/bin::/bin".into()),
        ];
        let env = minimal_env(parent, &[("FOO".into(), "bar".into())]);
        assert!(env.iter().any(|(k, v)| k == "HOME" && v == "/home/u"));
        assert!(
            env.iter()
                .any(|(k, v)| k == "PATH" && v == "/opt/bin:/usr/bin:/bin")
        );
        assert!(env.iter().any(|(k, v)| k == "FOO" && v == "bar"));
        assert!(!env.iter().any(|(k, _)| k == "ANTHROPIC_API_KEY"));
        assert!(!env.iter().any(|(k, _)| k == "HTTP_PROXY"));
    }

    #[test]
    fn child_does_not_inherit_parent_secret_env() {
        // Test directly with a non-shell binary (`env`) so shell builtins like SHLVL/PWD do not
        // confuse the check.
        let argv = vec!["env".to_string()];
        let o = run(&spec(&argv, NO_LIMIT)).unwrap();
        assert!(o.success());
        for line in o.stdout.lines() {
            let key = line.split('=').next().unwrap_or("");
            assert!(
                ALLOWED_ENV.contains(&key) || key == "PATH",
                "unexpected inherited env key: {key}"
            );
        }
    }

    #[test]
    fn stdin_file_delivers_brief_without_putting_it_in_argv() {
        let dir = tempfile::tempdir().unwrap();
        let brief = dir.path().join("brief.txt");
        let mut f = File::create(&brief).unwrap();
        writeln!(f, "secret brief contents").unwrap();
        let argv = vec!["cat".to_string()];
        let o = run(&Spec {
            argv: &argv,
            cwd: None,
            timeout: NO_LIMIT,
            env: &[],
            env_unset: &[],
            stdin_file: Some(&brief),
        })
        .unwrap();
        assert!(o.success());
        assert_eq!(o.stdout, "secret brief contents\n");
    }

    /// The child's script waits for the file `$0`, so that the test can take hold of the
    /// child's output first: as a process that left the group does, the test stays outside it.
    fn after_go(then: &str, go: &Path) -> Vec<String> {
        let script = format!("while [ ! -e \"$0\" ]; do sleep 0.01; done; {then}");
        let go = go.to_str().unwrap().to_owned();
        vec!["sh".to_string(), "-c".into(), script, go]
    }

    fn hold_output(pid: u32) -> File {
        std::fs::OpenOptions::new()
            .write(true)
            .open(format!("/proc/{pid}/fd/1"))
            .unwrap()
    }

    /// The outcome of `run_harness` for a child whose output is held open from outside its
    /// group. A run that waits for the pipe to close never returns: the wait for it here is only
    /// there to fail instead of hanging.
    fn held_run(then: &str, timeout: Duration) -> Outcome {
        let dir = tempfile::tempdir().unwrap();
        let go = dir.path().join("go");
        let argv = after_go(then, &go);
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let mut held = None;
            let outcome = run_harness(&spec(&argv, timeout), |pid| {
                held = Some(hold_output(pid));
                File::create(&go)?;
                Ok(())
            });
            tx.send(outcome.unwrap()).unwrap();
        });
        match rx.recv_timeout(Duration::from_secs(120)) {
            Ok(HarnessOutcome::Completed(outcome)) => outcome,
            other => panic!("the run did not end: {other:?}"),
        }
    }

    #[test]
    fn output_held_open_outside_the_group_does_not_hold_a_harness_run() {
        let ended = held_run("printf out; exit 3", NO_LIMIT);
        assert_eq!((ended.code, ended.timed_out), (Some(3), false));
        assert_eq!(ended.stdout, "out");

        let stopped = held_run("sleep 1000", Duration::from_secs(1));
        assert!(stopped.timed_out);
    }

    #[test]
    fn output_held_open_outside_the_group_does_not_hold_a_run() {
        let dir = tempfile::tempdir().unwrap();
        let go = dir.path().join("go");
        let pid_file = dir.path().join("go.pid");
        let mut argv = after_go("printf out; exit 3", &go);
        argv[2] = format!("echo $$ > \"$0.pid\"; {}", argv[2]);
        // `run` has no `on_spawn`: the child names itself in a file.
        let holder = thread::spawn(move || {
            let pid = loop {
                if let Ok(text) = std::fs::read_to_string(&pid_file)
                    && let Some(line) = text.strip_suffix('\n')
                {
                    break line.parse().unwrap();
                }
                thread::sleep(Duration::from_millis(5));
            };
            let held = hold_output(pid);
            File::create(&go).unwrap();
            held
        });
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || tx.send(run(&spec(&argv, NO_LIMIT)).unwrap()).unwrap());
        let outcome = rx.recv_timeout(Duration::from_secs(120)).unwrap();
        assert_eq!((outcome.code, outcome.stdout.as_str()), (Some(3), "out"));
        drop(holder.join().unwrap());
    }

    /// More than the pipes hold, and a child that leaves a process behind: all of it is taken.
    #[test]
    fn the_output_of_an_ended_child_is_taken_whole() {
        let o = sh("sleep 1000 & head -c 3000000 /dev/zero", NO_LIMIT);
        assert_eq!((o.code, o.stdout.len()), (Some(0), 3_000_000));
    }

    #[test]
    fn a_group_of_ended_uncollected_processes_does_not_run() {
        use std::os::unix::process::CommandExt as _;
        let mut child = Command::new("true").process_group(0).spawn().unwrap();
        wait_until_ended(child.id());
        assert!(group_exists(child.id()), "kill no longer reaches it");
        assert!(!group_runs(child.id()), "an ended group still counts");
        child.wait().unwrap();
    }

    /// Ids above any the kernel gives, so that no real process answers for them.
    const LEADER: u32 = 2_000_000_000;
    const CHILD: u32 = LEADER + 1;
    const PASSED_BY: u32 = LEADER + 2;

    /// Scan a made-up process table: what each listing returns, then the last one again, and
    /// what each `stat` file says.
    fn scan(listings: &[&[u32]], stat: &[(u32, &[u8])]) -> bool {
        let mut listed = 0;
        only_ended_processes(
            LEADER,
            || {
                let pids = listings[listed.min(listings.len() - 1)].to_vec();
                listed += 1;
                Ok(pids)
            },
            |path| {
                let pid: u32 = path
                    .parent()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .parse()
                    .unwrap();
                match stat.iter().find(|(of, _)| *of == pid) {
                    Some((_, text)) => Ok(text.to_vec()),
                    None => Err(std::io::ErrorKind::NotFound.into()),
                }
            },
        )
    }

    fn member(state: &str) -> Vec<u8> {
        format!("7 (a) {state} 1 {LEADER} 1").into_bytes()
    }

    #[test]
    fn a_member_started_while_the_table_was_read_is_found() {
        let (ended, sleeping) = (member("Z"), member("S"));
        let table: &[(u32, &[u8])] = &[(LEADER, &ended), (CHILD, &sleeping)];
        // Started after the listing passed its place: only the next listing has it.
        assert!(!scan(&[&[LEADER], &[LEADER, CHILD]], table));
        // Its parent was gone before it was read, and no member was seen twice.
        assert!(!scan(&[&[LEADER, PASSED_BY], &[LEADER, CHILD]], table));
        assert!(scan(&[&[LEADER, PASSED_BY], &[LEADER]], &table[..1]));
    }

    #[test]
    fn a_group_that_changes_at_every_listing_counts_as_running() {
        let mut next = LEADER;
        let ended = member("Z");
        assert!(!only_ended_processes(
            LEADER,
            || {
                next += 1;
                Ok(vec![next])
            },
            |_| Ok(ended.clone()),
        ));
    }

    #[test]
    fn a_process_that_cannot_be_read_may_run() {
        let denied = |_: &Path| Err(std::io::ErrorKind::PermissionDenied.into());
        assert!(!only_ended_processes(LEADER, || Ok(vec![CHILD]), denied));
        let ended = member("Z");
        assert!(!scan(
            &[&[LEADER, CHILD]],
            &[(LEADER, &ended), (CHILD, b"cut")]
        ));
    }

    #[test]
    fn a_name_that_is_no_text_is_read() {
        let mut running = b"7 (aaaaaaaaaaaaaa\xc3) S 1 ".to_vec();
        running.extend_from_slice(format!("{LEADER} 1").as_bytes());
        let ended = member("Z");
        assert!(!scan(
            &[&[LEADER, CHILD]],
            &[(LEADER, &ended), (CHILD, &running)]
        ));
    }

    #[test]
    fn completed_child_is_not_marked_timed_out_after_slow_on_spawn() {
        let argv = vec!["sh".to_string(), "-c".into(), "printf ok".into()];
        // `on_spawn` returns only when the child has ended, and no budget is left after it.
        let outcome = run_harness(&spec(&argv, Duration::ZERO), |pid| {
            wait_until_ended(pid);
            Ok(())
        })
        .unwrap();
        match outcome {
            HarnessOutcome::Completed(out) => {
                assert!(
                    !out.timed_out && out.code == Some(0),
                    "expected clean completion, got timed_out={} code={:?}",
                    out.timed_out,
                    out.code
                );
                assert_eq!(out.stdout, "ok");
            }
            HarnessOutcome::Interrupted { signal, .. } => {
                panic!("unexpected interruption by signal {signal}");
            }
        }
    }

    /// What a wait that wakes late finds: the budget is gone and the child is not yet reaped.
    #[test]
    fn a_child_that_ended_before_the_kill_is_not_timed_out() {
        let argv = vec!["sh".to_string(), "-c".into(), "exit 3".into()];
        let mut child = spawn_command(&spec(&argv, NO_LIMIT)).unwrap();
        wait_until_ended(child.id());
        let ended = end_at_deadline(&mut child).unwrap();
        assert_eq!(ended.and_then(|status| status.code()), Some(3));

        let argv = vec!["sleep".to_string(), "1000".into()];
        let mut child = spawn_command(&spec(&argv, NO_LIMIT)).unwrap();
        assert_eq!(end_at_deadline(&mut child).unwrap(), None);
    }
}
