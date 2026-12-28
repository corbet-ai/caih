//! `caih run` against small fake programs in a temporary directory: no real harness,
//! no network, no login. Every refusal below also checks the fake never started.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn quoted_array(items: &[&str]) -> String {
    let items: Vec<String> = items.iter().map(|i| quoted(i)).collect();
    format!("[{}]", items.join(", "))
}

/// Write an executable script through a child process. If this process held the file open for
/// writing, a parallel test starting a program at that moment would inherit the open file, and
/// running the script would fail with "Text file busy".
fn write_program(path: &Path, script: &str) {
    let mut writer = Command::new("/bin/sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    writer
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    assert!(writer.wait().unwrap().success());
}

struct FakeCard {
    argv: Vec<String>,
    brief_via: &'static str,
    output: &'static str,
    timeout: u64,
    env_extra: Vec<&'static str>,
    env_unset: Vec<&'static str>,
    launch_extra: &'static str,
}

impl FakeCard {
    fn new(argv: Vec<String>, brief_via: &'static str, output: &'static str) -> Self {
        Self {
            argv,
            brief_via,
            output,
            timeout: 30,
            env_extra: Vec::new(),
            env_unset: Vec::new(),
            launch_extra: "",
        }
    }

    fn text(argv: Vec<String>, brief_via: &'static str) -> Self {
        Self::new(argv, brief_via, "text")
    }
}

struct Scene {
    root: tempfile::TempDir,
    cards: PathBuf,
    work: PathBuf,
    brief: PathBuf,
    marker: PathBuf,
    bin: PathBuf,
}

const TEXT_BODY: &str = r#"
for a in "$@"; do printf 'arg=%s\n' "$a"; done
printf 'cwd=%s\n' "$PWD"
printf 'stdin=%s\n' "$(cat)"
if [ -n "${FAKE_EXTRA:-}" ]; then echo extra=yes; else echo extra=no; fi
if [ -n "${FAKE_UNSET:-}" ]; then echo unset=yes; else echo unset=no; fi
if [ -n "${SECRET_TOKEN:-}" ]; then echo secret=yes; else echo secret=no; fi
printf 'hello-from-fake\n'
"#;

const FAIL_BODY: &str = r#"
printf 'fake failure answer\n'
printf 'plain failure\n' >&2
exit 3
"#;

const JSON_OK_BODY: &str = r#"
cat >/dev/null
cat <<'EOF'
{"type":"result","result":"json answer","session_id":"sess-42","usage":{"input_tokens":11,"output_tokens":7,"cache_creation_input_tokens":3,"cache_read_input_tokens":2},"total_cost_usd":0.0125,"modelUsage":{"fake-model-x":{"outputTokens":7}}}
EOF
"#;

const JSON_ERR_BODY: &str = r#"
cat >/dev/null
cat <<'EOF'
{"type":"result","is_error":true,"result":"broken answer","session_id":"sess-9","usage":{"input_tokens":5,"output_tokens":1}}
EOF
"#;

impl Scene {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let cards = root.path().join("cards");
        let work = root.path().join("work");
        let bin = root.path().join("bin");
        for dir in [&cards, &work, &bin] {
            fs::create_dir_all(dir).unwrap();
        }
        let brief = root.path().join("brief.txt");
        fs::write(&brief, "BRIEF-TEXT-123\n").unwrap();
        let marker = root.path().join("started");
        Self {
            root,
            cards,
            work,
            brief,
            marker,
            bin,
        }
    }

    fn prog(&self, name: &str, body: &str) -> PathBuf {
        let path = self.bin.join(name);
        let script = format!(
            "#!/bin/sh\ntouch {}\n{body}",
            quoted(&self.marker.to_string_lossy())
        );
        write_program(&path, &script);
        path
    }

    fn cage_prog(&self, record: &Path) -> PathBuf {
        let path = self.bin.join("fakecage");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > {}\ndir=$1; shift\ncd \"$dir\" || exit 99\nexec \"$@\"\n",
            quoted(&record.to_string_lossy())
        );
        write_program(&path, &script);
        path
    }

    fn write_card(&self, card: &FakeCard) {
        let argv: Vec<String> = card.argv.iter().map(|a| quoted(a)).collect();
        let text = format!(
            r#"
harness = "fake"
binary = "fakeprog"
version = "1"
headless = "fakeprog"
model_flag = "--model"
list_models = "none"
permissions_flag = "none"
environment = []
login = "none"
quota_reading = "none"
notes = "none"
env_extra = {extra}
env_unset = {unset}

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

[[launches]]
id = "fake-launch"
argv = [{argv}]
brief_via = "{brief_via}"
output = "{output}"
timeout_secs = {timeout}
{launch_extra}"#,
            extra = quoted_array(&card.env_extra),
            unset = quoted_array(&card.env_unset),
            argv = argv.join(", "),
            brief_via = card.brief_via,
            output = card.output,
            timeout = card.timeout,
            launch_extra = card.launch_extra,
        );
        fs::write(self.cards.join("fake.toml"), text).unwrap();
    }

    fn caih(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_caih"));
        cmd.env_remove("CAIH_CARDS_DIR")
            .env_remove("CAI_PATH")
            .env_remove("XDG_CONFIG_HOME")
            .env("HOME", self.root.path());
        cmd
    }

    fn args(&self, harness: &str, launch: &str) -> Vec<String> {
        vec![
            "run".to_owned(),
            harness.to_owned(),
            launch.to_owned(),
            "--dir".to_owned(),
            self.work.to_string_lossy().into_owned(),
            "--brief".to_owned(),
            self.brief.to_string_lossy().into_owned(),
            "--cards-dir".to_owned(),
            self.cards.to_string_lossy().into_owned(),
        ]
    }

    fn run(&self, harness: &str, launch: &str, extra: &[&str]) -> Output {
        let mut args = self.args(harness, launch);
        args.extend(extra.iter().map(|s| s.to_string()));
        self.caih().args(&args).output().unwrap()
    }

    fn canonical_work(&self) -> PathBuf {
        fs::canonicalize(&self.work).unwrap()
    }

    fn not_started(&self) {
        assert!(!self.marker.exists(), "the fake harness was started");
    }
}

fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn json(out: &Output) -> serde_json::Value {
    serde_json::from_slice(&out.stdout).expect("stdout is one JSON object")
}

fn set_after(args: &mut [String], flag: &str, value: String) {
    let at = args.iter().position(|a| a == flag).unwrap();
    args[at + 1] = value;
}

#[test]
fn stdin_launch_fills_model_and_delivers_the_brief_on_stdin() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", TEXT_BODY);
    scene.write_card(&FakeCard::text(
        vec![
            prog.to_string_lossy().into_owned(),
            "--model".to_owned(),
            "{model}".to_owned(),
            "plain".to_owned(),
        ],
        "stdin",
    ));
    let out = scene.run(
        "fake",
        "fake-launch",
        &["--no-cage", "--model", "fake-model"],
    );
    assert_eq!(code(&out), 0, "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.contains("arg=--model\narg=fake-model\narg=plain\n"),
        "{text}"
    );
    assert!(text.contains("stdin=BRIEF-TEXT-123\n"), "{text}");
    assert!(
        text.contains(&format!("cwd={}\n", scene.canonical_work().display())),
        "{text}"
    );
    assert!(text.contains("hello-from-fake\n"), "{text}");
    for line in text.lines().filter(|l| l.starts_with("arg=")) {
        assert!(
            !line.contains("BRIEF-TEXT-123"),
            "brief text in argv: {line}"
        );
    }
    // One stderr line with tokens, cost and time; unreported values are `-`, never 0.
    let err = stderr(&out);
    assert_eq!(err.lines().count(), 1, "{err}");
    for needle in [
        "tokens_in=-",
        "tokens_out=-",
        "tokens_cached=-",
        "cost=-",
        "seconds=",
    ] {
        assert!(err.contains(needle), "{needle}: {err}");
    }
    assert!(
        !scene.work.join("brief.md").exists(),
        "stdin brief was copied"
    );
}

#[test]
fn unknown_harness_and_launch_name_the_known_ones() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", TEXT_BODY);
    scene.write_card(&FakeCard::text(
        vec![prog.to_string_lossy().into_owned()],
        "stdin",
    ));
    let out = scene.run("nope", "fake-launch", &["--no-cage"]);
    assert_eq!(code(&out), 2, "{}", stdout(&out));
    assert!(stderr(&out).contains("unknown harness"), "{}", stderr(&out));
    assert!(stderr(&out).contains("fake"), "{}", stderr(&out));
    scene.not_started();

    let out = scene.run("fake", "nope", &["--no-cage"]);
    assert_eq!(code(&out), 2);
    assert!(stderr(&out).contains("unknown launch"), "{}", stderr(&out));
    assert!(stderr(&out).contains("fake-launch"), "{}", stderr(&out));
    scene.not_started();
}

#[test]
fn missing_dir_and_missing_or_directory_brief_are_refused() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", TEXT_BODY);
    scene.write_card(&FakeCard::text(
        vec![prog.to_string_lossy().into_owned()],
        "stdin",
    ));
    let missing_dir = scene.root.path().join("no-such-dir");
    let mut args = scene.args("fake", "fake-launch");
    set_after(
        &mut args,
        "--dir",
        missing_dir.to_string_lossy().into_owned(),
    );
    args.push("--no-cage".to_owned());
    let out = scene.caih().args(&args).output().unwrap();
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(stderr(&out).contains("work directory"), "{}", stderr(&out));

    let out = scene.run("fake", "fake-launch", &["--no-cage"]);
    assert_eq!(code(&out), 0, "the right case still works");

    let mut args = scene.args("fake", "fake-launch");
    set_after(
        &mut args,
        "--brief",
        scene
            .root
            .path()
            .join("no-such-brief")
            .to_string_lossy()
            .into_owned(),
    );
    args.push("--no-cage".to_owned());
    let out = scene.caih().args(&args).output().unwrap();
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(stderr(&out).contains("brief"), "{}", stderr(&out));

    let mut args = scene.args("fake", "fake-launch");
    set_after(
        &mut args,
        "--brief",
        scene.work.to_string_lossy().into_owned(),
    );
    args.push("--no-cage".to_owned());
    let out = scene.caih().args(&args).output().unwrap();
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(stderr(&out).contains("regular file"), "{}", stderr(&out));
}

#[test]
fn a_model_placeholder_needs_a_model_and_other_placeholders_are_refused() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", TEXT_BODY);
    let prog_text = prog.to_string_lossy().into_owned();
    scene.write_card(&FakeCard::text(
        vec![prog_text.clone(), "{model}".to_owned()],
        "stdin",
    ));
    let out = scene.run("fake", "fake-launch", &["--no-cage"]);
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(stderr(&out).contains("--model"), "{}", stderr(&out));
    scene.not_started();

    scene.write_card(&FakeCard::text(
        vec![prog_text, "{bogus}".to_owned()],
        "stdin",
    ));
    let out = scene.run("fake", "fake-launch", &["--no-cage", "--model", "m"]);
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(stderr(&out).contains("{bogus}"), "{}", stderr(&out));
    scene.not_started();
}

#[test]
fn file_arg_launch_copies_the_brief_into_the_work_directory() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", TEXT_BODY);
    scene.write_card(&FakeCard::text(
        vec![
            prog.to_string_lossy().into_owned(),
            "Read the brief file {brief_file} and carry out the task described there.".to_owned(),
        ],
        "file-arg",
    ));
    let out = scene.run("fake", "fake-launch", &["--no-cage"]);
    assert_eq!(code(&out), 0, "stderr: {}", stderr(&out));
    let dest = scene.canonical_work().join("brief.md");
    assert!(
        stdout(&out).contains(&format!("arg=Read the brief file {} and", dest.display())),
        "{}",
        stdout(&out)
    );
    assert_eq!(fs::read(&dest).unwrap(), b"BRIEF-TEXT-123\n");
    assert!(stdout(&out).contains("stdin=\n"), "{}", stdout(&out));
}

#[test]
fn a_different_existing_brief_md_is_refused_and_an_identical_one_kept() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", TEXT_BODY);
    scene.write_card(&FakeCard::text(
        vec![
            prog.to_string_lossy().into_owned(),
            "Read {brief_file}".to_owned(),
        ],
        "file-arg",
    ));
    let dest = scene.work.join("brief.md");
    fs::write(&dest, "old brief\n").unwrap();
    let out = scene.run("fake", "fake-launch", &["--no-cage"]);
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(stderr(&out).contains("different"), "{}", stderr(&out));
    scene.not_started();
    assert_eq!(fs::read_to_string(&dest).unwrap(), "old brief\n");

    fs::write(&dest, "BRIEF-TEXT-123\n").unwrap();
    let out = scene.run("fake", "fake-launch", &["--no-cage"]);
    assert_eq!(code(&out), 0, "stderr: {}", stderr(&out));
    assert_eq!(fs::read_to_string(&dest).unwrap(), "BRIEF-TEXT-123\n");
}

#[test]
fn exactly_one_of_cage_and_no_cage_is_required() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", TEXT_BODY);
    let cage = scene.cage_prog(&scene.root.path().join("cage-args.txt"));
    scene.write_card(&FakeCard::text(
        vec![prog.to_string_lossy().into_owned()],
        "stdin",
    ));
    for extra in [
        vec![],
        vec!["--cage", cage.to_str().unwrap(), "--no-cage"],
        vec!["--cage", "relative/cage"],
        vec!["--cage", "/no-such-dir-xyz/cage"],
    ] {
        let out = scene.run("fake", "fake-launch", &extra);
        assert_eq!(code(&out), 2, "{extra:?}: {}", stderr(&out));
        scene.not_started();
    }
    let out = scene.run("fake", "fake-launch", &["--no-cage"]);
    assert_eq!(code(&out), 0, "the right case still works");
}

#[test]
fn a_cage_gets_the_directory_then_the_harness_argv() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", TEXT_BODY);
    let prog_text = prog.to_string_lossy().into_owned();
    let record = scene.root.path().join("cage-args.txt");
    let cage = scene.cage_prog(&record);

    scene.write_card(&FakeCard::text(
        vec![
            prog_text.clone(),
            "Read the brief file {brief_file}".to_owned(),
        ],
        "file-arg",
    ));
    let out = scene.run("fake", "fake-launch", &["--cage", cage.to_str().unwrap()]);
    assert_eq!(code(&out), 0, "stderr: {}", stderr(&out));
    let lines: Vec<String> = fs::read_to_string(&record)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    let dest = scene.canonical_work().join("brief.md");
    assert_eq!(
        lines,
        vec![
            scene.canonical_work().to_string_lossy().into_owned(),
            prog_text.clone(),
            format!("Read the brief file {}", dest.display()),
        ]
    );
    assert!(fs::read(&dest).unwrap() == b"BRIEF-TEXT-123\n");

    // The brief on stdin also reaches the harness through the cage.
    fs::remove_file(&scene.marker).unwrap();
    scene.write_card(&FakeCard::text(
        vec![prog_text.clone(), "{model}".to_owned()],
        "stdin",
    ));
    let out = scene.run(
        "fake",
        "fake-launch",
        &["--cage", cage.to_str().unwrap(), "--model", "m2"],
    );
    assert_eq!(code(&out), 0, "stderr: {}", stderr(&out));
    assert!(
        stdout(&out).contains("stdin=BRIEF-TEXT-123\n"),
        "{}",
        stdout(&out)
    );
    let lines: Vec<String> = fs::read_to_string(&record)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(lines[1..], [prog_text, "m2".to_owned()]);
}

#[test]
fn confined_and_sandbox_launches_are_refused_without_a_cage() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", TEXT_BODY);
    let prog_text = prog.to_string_lossy().into_owned();
    let cage = scene.cage_prog(&scene.root.path().join("cage-args.txt"));

    for (extra, needle) in [
        ("confinement = \"read-only\"\n", "confinement"),
        ("sandbox_profile = \"reviewer\"\n", "sandbox_profile"),
    ] {
        let mut card = FakeCard::text(vec![prog_text.clone()], "stdin");
        card.launch_extra = extra;
        scene.write_card(&card);
        if scene.marker.exists() {
            fs::remove_file(&scene.marker).unwrap();
        }
        let out = scene.run("fake", "fake-launch", &["--no-cage"]);
        assert_eq!(code(&out), 2, "{extra}: {}", stderr(&out));
        assert!(stderr(&out).contains(needle), "{}", stderr(&out));
        scene.not_started();

        let out = scene.run("fake", "fake-launch", &["--cage", cage.to_str().unwrap()]);
        assert_eq!(code(&out), 0, "{extra} with cage: {}", stderr(&out));
    }
}

#[test]
fn a_remote_launch_is_refused_with_and_without_a_cage() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", TEXT_BODY);
    let cage = scene.cage_prog(&scene.root.path().join("cage-args.txt"));
    let mut card = FakeCard::text(vec![prog.to_string_lossy().into_owned()], "stdin");
    card.launch_extra = "[launches.remote]\nhost = \"example.invalid\"\nremote_workdir = \"/tmp/remote-work\"\nbundle_argv = []\ncopy_argv = []\nunpack_argv = []\nfetch_argv = []\ncleanup_argv = []\n";
    scene.write_card(&card);
    for extra in [vec!["--no-cage"], vec!["--cage", cage.to_str().unwrap()]] {
        let out = scene.run("fake", "fake-launch", &extra);
        assert_eq!(code(&out), 2, "{extra:?}: {}", stderr(&out));
        assert!(stderr(&out).contains("remote"), "{}", stderr(&out));
        scene.not_started();
    }
}

#[test]
fn timeout_may_only_shorten_the_card_timeout() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", TEXT_BODY);
    scene.write_card(&FakeCard::text(
        vec![prog.to_string_lossy().into_owned()],
        "stdin",
    ));
    let out = scene.run("fake", "fake-launch", &["--no-cage", "--timeout", "31"]);
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(stderr(&out).contains("longer"), "{}", stderr(&out));
    scene.not_started();

    for secs in ["30", "1"] {
        let out = scene.run("fake", "fake-launch", &["--no-cage", "--timeout", secs]);
        assert_eq!(code(&out), 0, "--timeout {secs}: {}", stderr(&out));
    }
}

#[test]
fn a_run_that_outlasts_the_timeout_exits_124() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", "sleep 10\n");
    scene.write_card(&FakeCard::text(
        vec![prog.to_string_lossy().into_owned()],
        "stdin",
    ));
    let started = Instant::now();
    let out = scene.run(
        "fake",
        "fake-launch",
        &["--no-cage", "--timeout", "1", "--json"],
    );
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "timeout was not enforced"
    );
    assert_eq!(code(&out), 124, "{}", stderr(&out));
    let value = json(&out);
    assert_eq!(value["error_kind"], "timed_out");
    assert!(value["exit_code"].is_null(), "{value}");
    assert!(value["tokens_in"].is_null(), "{value}");
    assert!(value["seconds"].as_f64().unwrap() >= 0.9, "{value}");
}

#[test]
fn json_reports_what_the_harness_reported_and_null_for_the_rest() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", JSON_OK_BODY);
    scene.write_card(&FakeCard::new(
        vec![prog.to_string_lossy().into_owned()],
        "stdin",
        "claude-json",
    ));
    let out = scene.run("fake", "fake-launch", &["--no-cage", "--json"]);
    assert_eq!(code(&out), 0, "stderr: {}", stderr(&out));
    let value = json(&out);
    assert_eq!(value["harness"], "fake");
    assert_eq!(value["launch"], "fake-launch");
    assert_eq!(value["model"], "fake-model-x");
    assert_eq!(value["session_id"], "sess-42");
    assert_eq!(value["answer"], "json answer");
    assert_eq!(value["tokens_in"], 11);
    assert_eq!(value["tokens_out"], 7);
    assert_eq!(value["tokens_cached"], 5);
    assert!(
        (value["cost"].as_f64().unwrap() - 0.0125).abs() < 1e-12,
        "{value}"
    );
    assert!(value["seconds"].as_f64().unwrap() > 0.0, "{value}");
    assert_eq!(value["exit_code"], 0);
    assert!(value["error_kind"].is_null(), "{value}");
    assert!(value["retry_after_secs"].is_null(), "{value}");

    // A text harness reports no tokens, cost, session or model: null, never 0.
    let prog = scene.prog("fakeprog", TEXT_BODY);
    scene.write_card(&FakeCard::text(
        vec![prog.to_string_lossy().into_owned()],
        "stdin",
    ));
    let out = scene.run(
        "fake",
        "fake-launch",
        &["--no-cage", "--json", "--model", "unused-model"],
    );
    assert_eq!(code(&out), 0, "stderr: {}", stderr(&out));
    let value = json(&out);
    for field in [
        "tokens_in",
        "tokens_out",
        "tokens_cached",
        "cost",
        "session_id",
        "model",
    ] {
        assert!(value[field].is_null(), "{field}: {value}");
    }
    assert!(
        value["answer"]
            .as_str()
            .unwrap()
            .contains("hello-from-fake"),
        "{value}"
    );
}

#[test]
fn a_failed_harness_and_an_error_answer_exit_1() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", FAIL_BODY);
    scene.write_card(&FakeCard::text(
        vec![prog.to_string_lossy().into_owned()],
        "stdin",
    ));
    let out = scene.run("fake", "fake-launch", &["--no-cage", "--json"]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let value = json(&out);
    assert_eq!(value["exit_code"], 3);
    assert_eq!(value["error_kind"], "non_zero_exit");
    assert_eq!(value["answer"], "fake failure answer\n");
    assert_eq!(value["stderr"], "plain failure\n");

    let out = scene.run("fake", "fake-launch", &["--no-cage"]);
    assert_eq!(code(&out), 1);
    assert!(stderr(&out).contains("plain failure"), "{}", stderr(&out));
    assert!(
        stdout(&out).starts_with("fake failure answer\n"),
        "{}",
        stdout(&out)
    );

    // Exit 0 from the harness, but its answer is an error.
    let prog = scene.prog("fakeprog", JSON_ERR_BODY);
    scene.write_card(&FakeCard::new(
        vec![prog.to_string_lossy().into_owned()],
        "stdin",
        "claude-json",
    ));
    let out = scene.run("fake", "fake-launch", &["--no-cage", "--json"]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let value = json(&out);
    assert_eq!(value["exit_code"], 0);
    assert_eq!(value["error_kind"], "harness_error");
    assert_eq!(value["answer"], "broken answer");
    assert_eq!(value["session_id"], "sess-9");
}

#[test]
fn card_environment_is_passed_unset_wins_and_secrets_stay_out() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", TEXT_BODY);
    let prog_text = prog.to_string_lossy().into_owned();

    let mut card = FakeCard::text(vec![prog_text.clone()], "stdin");
    card.env_extra = vec!["FAKE_EXTRA"];
    card.env_unset = vec!["FAKE_UNSET"];
    scene.write_card(&card);
    let mut args = scene.args("fake", "fake-launch");
    args.push("--no-cage".to_owned());
    let out = scene
        .caih()
        .env("FAKE_EXTRA", "on")
        .env("FAKE_UNSET", "on")
        .env("SECRET_TOKEN", "topsecret-test-value")
        .args(&args)
        .output()
        .unwrap();
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("extra=yes\n"), "{text}");
    assert!(text.contains("unset=no\n"), "{text}");
    assert!(text.contains("secret=no\n"), "{text}");
    assert!(!text.contains("topsecret-test-value"), "{text}");

    // A name in both lists is removed, and a missing extra variable is simply absent.
    let mut card = FakeCard::text(vec![prog_text], "stdin");
    card.env_extra = vec!["FAKE_EXTRA", "FAKE_UNSET"];
    card.env_unset = vec!["FAKE_UNSET"];
    scene.write_card(&card);
    let out = scene
        .caih()
        .env("FAKE_UNSET", "on")
        .args(&args)
        .output()
        .unwrap();
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("extra=no\n"), "{text}");
    assert!(text.contains("unset=no\n"), "{text}");
}

#[test]
fn a_bare_program_name_is_found_on_path_and_refused_when_missing() {
    let scene = Scene::new();
    scene.prog("fakebareprog", TEXT_BODY);
    let mut card = FakeCard::text(vec!["fakebareprog".to_owned()], "stdin");
    scene.write_card(&card);
    let path = format!(
        "{}:{}",
        scene.bin.display(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned())
    );
    let out = scene
        .caih()
        .env("PATH", &path)
        .args({
            let mut a = scene.args("fake", "fake-launch");
            a.push("--no-cage".to_owned());
            a
        })
        .output()
        .unwrap();
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(stdout(&out).contains("hello-from-fake\n"));

    card.argv = vec!["fake-no-such-prog-xyz".to_owned()];
    scene.write_card(&card);
    if scene.marker.exists() {
        fs::remove_file(&scene.marker).unwrap();
    }
    let out = scene
        .caih()
        .env("PATH", "/usr/bin:/bin")
        .args({
            let mut a = scene.args("fake", "fake-launch");
            a.push("--no-cage".to_owned());
            a
        })
        .output()
        .unwrap();
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(stderr(&out).contains("not found"), "{}", stderr(&out));
    scene.not_started();
}

#[test]
fn embedded_cards_are_used_without_a_cards_dir() {
    let scene = Scene::new();
    let mut args = vec![
        "run".to_owned(),
        "nope".to_owned(),
        "whatever".to_owned(),
        "--dir".to_owned(),
        scene.work.to_string_lossy().into_owned(),
        "--brief".to_owned(),
        scene.brief.to_string_lossy().into_owned(),
        "--no-cage".to_owned(),
    ];
    // Run where ./cards does not exist, so only the built-in cards can answer.
    let out = scene
        .caih()
        .current_dir(&scene.work)
        .args(&args)
        .output()
        .unwrap();
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    let err = stderr(&out);
    assert!(err.contains("unknown harness"), "{err}");
    for known in ["agy", "claude", "codex", "opencode"] {
        assert!(err.contains(known), "known list without {known}: {err}");
    }

    args[1] = "codex".to_owned();
    args[2] = "nope".to_owned();
    let out = scene
        .caih()
        .current_dir(&scene.work)
        .args(&args)
        .output()
        .unwrap();
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(stderr(&out).contains("codex-astra"), "{}", stderr(&out));
}

#[test]
fn interrupted_runs_exit_130_and_143() {
    let scene = Scene::new();
    let prog = scene.prog("fakeprog", "sleep 10\n");
    scene.write_card(&FakeCard::text(
        vec![prog.to_string_lossy().into_owned()],
        "stdin",
    ));
    for (signal, want, json_mode) in [("INT", 130, true), ("TERM", 143, false)] {
        if scene.marker.exists() {
            fs::remove_file(&scene.marker).unwrap();
        }
        let mut args = scene.args("fake", "fake-launch");
        args.push("--no-cage".to_owned());
        if json_mode {
            args.push("--json".to_owned());
        }
        let child = scene
            .caih()
            .args(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !scene.marker.exists() {
            assert!(Instant::now() < deadline, "fake harness never started");
            std::thread::sleep(Duration::from_millis(10));
        }
        Command::new("kill")
            .args([format!("-{signal}"), child.id().to_string()])
            .status()
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(code(&out), want, "signal {signal}: {}", stderr(&out));
        if json_mode {
            let value = json(&out);
            assert!(value["answer"].is_null(), "{value}");
            assert!(value["exit_code"].is_null(), "{value}");
            assert_eq!(value["error_kind"], "killed_by_signal");
        }
    }
}
