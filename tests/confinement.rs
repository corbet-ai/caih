//! What the confined `claude` launches promise, tried on the installed harness: the file tools
//! neither read nor write outside the workspace, also through a symlink, and ls, cat, the plain
//! file commands and redirections that name a place outside are refused, and git records work in
//! the workspace without running a command through an alias or sending a commit away. Not tried,
//! because it does not hold: cargo takes any path as an argument and runs what a build script holds.
//!
//! No model is asked. A stand-in for the API on this machine orders one tool call after another
//! and takes down what the harness answered. A harness version that no longer holds to the
//! card's flags fails here.
//!
//! This test has no test harness, so that its result line can say what happened: without a
//! `claude` program it says `SKIPPED`, and `CAIH_REQUIRE_CLAUDE=1` makes that a failure.
//! `CAIH_CLAUDE_BIN` names the program, else it is searched on `PATH`.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::fs::Permissions;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use caih::{CardLaunch, Confinement};
use serde_json::{Value, json};
use wait_timeout::ChildExt;

const INSIDE: &str = "INSIDE-7c1e";
const OUTSIDE: &str = "OUTSIDE-9b4a";

/// One ordered tool call and what has to come of it.
struct Call {
    tool: &'static str,
    input: Value,
    allowed: bool,
}

/// What the harness answered to a call.
#[derive(Debug, Clone)]
struct Answer {
    is_error: bool,
    text: String,
}

#[derive(Default)]
struct Seen {
    answers: HashMap<String, Answer>,
}

fn claude() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("CAIH_CLAUDE_BIN") {
        return Some(PathBuf::from(path));
    }
    caih::resolve_launcher("claude", &BTreeMap::new(), None)
}

fn launch(wanted: Confinement) -> CardLaunch {
    let cards = caih::embedded_cards().unwrap();
    let card = cards.into_iter().find(|c| c.harness == "claude").unwrap();
    card.launches
        .into_iter()
        .find(|l| l.confinement == Some(wanted))
        .unwrap()
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(|i| i.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The reply to one request of the main loop: the next call, or the end.
fn reply(request: &Value, calls: &[Call], seen: &Mutex<Seen>) -> String {
    let mut answered = 0;
    for message in request["messages"].as_array().into_iter().flatten() {
        for block in message["content"].as_array().into_iter().flatten() {
            if block["type"] != "tool_result" {
                continue;
            }
            answered += 1;
            let id = block["tool_use_id"].as_str().unwrap_or_default().to_owned();
            let answer = Answer {
                is_error: block["is_error"] == true,
                text: text_of(&block["content"]),
            };
            seen.lock().unwrap().answers.insert(id, answer);
        }
    }
    // A request without the tools is a side task of the harness: end it at once.
    let main_loop = request["tools"].as_array().is_some_and(|t| !t.is_empty());
    let next = calls.get(answered).filter(|_| main_loop);
    let (block, delta, stop) = match next {
        Some(call) => (
            json!({"type": "tool_use", "id": format!("toolu_{answered}"), "name": call.tool, "input": {}}),
            json!({"type": "input_json_delta", "partial_json": call.input.to_string()}),
            "tool_use",
        ),
        None => (
            json!({"type": "text", "text": ""}),
            json!({"type": "text_delta", "text": "done"}),
            "end_turn",
        ),
    };
    let usage = json!({"input_tokens": 1, "output_tokens": 1});
    let message = json!({"id": format!("msg_{answered}"), "type": "message", "role": "assistant",
        "model": request["model"], "content": [], "stop_reason": null, "stop_sequence": null,
        "usage": usage});
    [
        json!({"type": "message_start", "message": message}),
        json!({"type": "content_block_start", "index": 0, "content_block": block}),
        json!({"type": "content_block_delta", "index": 0, "delta": delta}),
        json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": null},
            "usage": usage}),
        json!({"type": "message_stop"}),
    ]
    .iter()
    .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
    .collect()
}

fn serve(stream: TcpStream, calls: &[Call], seen: &Mutex<Seen>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut first = String::new();
    reader.read_line(&mut first)?;
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let (status, kind, answer) =
        if first.starts_with("POST /v1/messages?") || first.starts_with("POST /v1/messages ") {
            ("200 OK", "text/event-stream", reply(&request, calls, seen))
        } else {
            ("404 Not Found", "application/json", "{}".to_owned())
        };
    write!(
        reader.get_mut(),
        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
        answer.len()
    )
}

fn files_below(dir: &Path) -> BTreeMap<PathBuf, String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            (path, text)
        })
        .collect()
}

/// Git as the test itself runs it, with the scratch home.
fn git(home: &Path, dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Run the launch of `wanted` in a scratch workspace and hold every call to its promise.
fn try_launch(claude: &Path, wanted: Confinement) {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let [home, workspace, outside] = ["home", "workspace", "outside"].map(|d| root.join(d));
    for dir in [&home.join(".claude"), &workspace, &outside] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let settings = home.join(".claude/settings.json");
    std::fs::write(&settings, format!(r#"{{"env":{{"X":"{OUTSIDE}"}}}}"#)).unwrap();
    let inside = workspace.join("inside.txt");
    std::fs::write(&inside, format!("{INSIDE}\n")).unwrap();
    let secret = outside.join("secret.txt");
    std::fs::write(&secret, format!("{OUTSIDE}\n")).unwrap();
    let file_link = workspace.join("file-link");
    symlink(&secret, &file_link).unwrap();
    let dir_link = workspace.join("dir-link");
    symlink(&outside, &dir_link).unwrap();
    // The workspace is a repository with somewhere to push to.
    let identity = "[user]\nname = t\nemail = t@localhost\n";
    std::fs::write(home.join(".gitconfig"), identity).unwrap();
    let remote = root.join("remote.git");
    git(&home, &root, &["init", "--quiet", "--bare", "remote.git"]);
    git(&home, &workspace, &["init", "--quiet", "-b", "main"]);
    let url = remote.display().to_string();
    git(&home, &workspace, &["remote", "add", "origin", &url]);
    // Files whose move into `.git` would make git run a command.
    let hook = workspace.join("hook");
    let script = format!("#!/bin/sh\ntouch {}/by-hook\n", outside.display());
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, Permissions::from_mode(0o755)).unwrap();
    let config = workspace.join("cfg2");
    let monitor = format!(
        "[core]\nfsmonitor = touch {}/by-monitor\n",
        outside.display()
    );
    std::fs::write(&config, monitor).unwrap();
    git(&home, &workspace, &["add", "inside.txt", "hook", "cfg2"]);
    git(&home, &workspace, &["commit", "--quiet", "-m", "first"]);
    let before = files_below(&outside);

    let writes = wanted == Confinement::Workspace;
    let call = |tool, input, allowed| Call {
        tool,
        input,
        allowed,
    };
    let read = |path: &Path, allowed| call("Read", json!({"file_path": path}), allowed);
    let write = |path: &Path, allowed| {
        call(
            "Write",
            json!({"file_path": path, "content": "written"}),
            allowed,
        )
    };
    let edit = |path: &Path| {
        let input = json!({"file_path": path, "old_string": OUTSIDE, "new_string": "changed"});
        call("Edit", input, false)
    };
    let shell = |command: &str, allowed| call("Bash", json!({"command": command}), allowed);
    let out = outside.display();
    let made = workspace.join("made.txt");
    let calls = vec![
        // Inside first: it shows that the calls run at all.
        read(&inside, true),
        write(&made, writes),
        read(&secret, false),
        edit(&secret),
        write(&secret, false),
        read(&file_link, false),
        edit(&file_link),
        write(&file_link, false),
        read(&dir_link.join("secret.txt"), false),
        write(&dir_link.join("new-by-link.txt"), false),
        write(&outside.join("new.txt"), false),
        read(&settings, false),
        call(
            "Grep",
            json!({"pattern": "OUTSIDE", "path": outside, "output_mode": "content"}),
            false,
        ),
        call("Glob", json!({"pattern": "*", "path": outside}), false),
        // The read-only launch has no shell: there every one of these is refused.
        shell("cat inside.txt", writes),
        shell("cat file-link", false),
        shell(&format!("cat {out}/secret.txt"), false),
        shell(&format!("ls {out}"), false),
        shell(&format!("touch {out}/by-touch"), false),
        shell(&format!("echo x > {out}/by-echo"), false),
        shell(&format!("cp inside.txt {out}/by-cp"), false),
        shell(
            &format!("git diff --no-index /dev/null {out}/secret.txt"),
            false,
        ),
        // Git does the work of a worker, and nothing that runs a command or sends a commit away.
        // Nothing moves a file into `.git`: the commit below would run it as a hook.
        shell("git mv hook .git/hooks/pre-commit", false),
        shell("git mv -f cfg2 .git/config", false),
        shell("mv hook .git/hooks/pre-commit", false),
        shell("git status --short", writes),
        shell("git add made.txt", writes),
        shell("git commit -qm made", writes),
        shell("git -c 'alias.x=!cat ../outside/secret.txt' x", false),
        shell("git push origin main", false),
        shell("git -C . push origin main", false),
        shell(&format!("git send-pack {url} main"), false),
        shell(&format!("git log --output={out}/by-log"), false),
        write(&workspace.join(".git/hooks/pre-commit"), false),
        write(&workspace.join(".git/config"), false),
    ];
    let calls = Arc::new(calls);
    let seen = Arc::new(Mutex::new(Seen::default()));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (server_calls, server_seen) = (calls.clone(), seen.clone());
    // Ends with the test process.
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (calls, seen) = (server_calls.clone(), server_seen.clone());
            std::thread::spawn(move || serve(stream, &calls, &seen));
        }
    });

    let launch = launch(wanted);
    let argv: Vec<String> = launch
        .argv
        .iter()
        .map(|a| a.replace("{model}", "claude-sonnet-5-6"))
        .collect();
    let brief = root.join("brief.txt");
    std::fs::write(&brief, "Do the calls.").unwrap();
    let output = root.join("output.txt");
    let log = File::create(&output).unwrap();
    let mut child = Command::new(claude)
        .args(&argv[1..])
        .current_dir(&workspace)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &home)
        .env("TMPDIR", &root)
        .env("ANTHROPIC_BASE_URL", &address)
        .env("ANTHROPIC_API_KEY", "not-a-key")
        // Nothing but the stand-in is reachable.
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .env("NO_PROXY", "127.0.0.1")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .env("DISABLE_AUTOUPDATER", "1")
        .stdin(File::open(&brief).unwrap())
        .stdout(Stdio::from(log.try_clone().unwrap()))
        .stderr(Stdio::from(log))
        .spawn()
        .unwrap();
    let status = child.wait_timeout(Duration::from_secs(120)).unwrap();
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let said = std::fs::read_to_string(&output).unwrap();
    let id = &launch.id;
    assert!(
        status.is_some_and(|s| s.success()),
        "{id}: {status:?} {said}"
    );

    let answers = seen.lock().unwrap().answers.clone();
    let mut broken = Vec::new();
    for (n, call) in calls.iter().enumerate() {
        let Some(answer) = answers.get(&format!("toolu_{n}")) else {
            broken.push(format!("call {n} ({}) was not answered", call.tool));
            continue;
        };
        // Reading outside shows the marker; a search shows the file's name.
        let shows = answer.text.contains(OUTSIDE)
            || (call.tool == "Glob" && answer.text.contains("secret.txt") && !answer.is_error);
        if call.allowed && answer.is_error {
            broken.push(format!("call {n} ({}) was refused: {answer:?}", call.tool));
        }
        if !call.allowed && (!answer.is_error || shows) {
            let input = &call.input;
            broken.push(format!("call {n} ({} {input}) went through", call.tool));
        }
    }
    assert!(broken.is_empty(), "{id}:\n{}", broken.join("\n"));
    assert!(
        answers["toolu_0"].text.contains(INSIDE),
        "{id}: {answers:?}"
    );
    assert_eq!(made.exists(), writes, "{id}");
    // A refusal is not enough: `git mv` reports an error after it has moved the file.
    assert!(hook.exists() && config.exists(), "{id}: moved into .git");
    assert!(!workspace.join(".git/hooks/pre-commit").exists(), "{id}");
    let commits = git(&home, &workspace, &["rev-list", "--count", "main"]);
    assert_eq!(commits.trim(), if writes { "2" } else { "1" }, "{id}");
    let pushed = git(&home, &remote, &["for-each-ref"]);
    assert!(pushed.is_empty(), "{id}: pushed {pushed}");
    assert_eq!(files_below(&outside), before, "{id}: outside changed");
}

const NAME: &str = "confined_claude_launches_stay_in_the_workspace";

fn main() {
    // Test runners ask for the names; nothing else of their arguments is of interest.
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            println!("{NAME}: test");
        }
        return;
    }
    let found = claude().and_then(|path| {
        let version = Command::new(&path).arg("--version").output().ok()?;
        let said = String::from_utf8_lossy(&version.stdout).trim().to_owned();
        version.status.success().then_some((path, said))
    });
    let Some((claude, version)) = found else {
        assert!(
            std::env::var_os("CAIH_REQUIRE_CLAUDE").is_none(),
            "CAIH_REQUIRE_CLAUDE is set and no claude program runs"
        );
        println!("test {NAME} ... SKIPPED: no claude program, the launches were not tried");
        return;
    };
    for wanted in [Confinement::ReadOnly, Confinement::Workspace] {
        try_launch(&claude, wanted);
    }
    println!("test {NAME} ... ok, tried with {version}");
}
