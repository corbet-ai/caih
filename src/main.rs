use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use caih::load_cards;
use caih::sessions::{Session, SessionRegistry, SessionState, now_rfc3339, validate_note};

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(Error::Usage(msg)) => {
            eprintln!("{msg}");
            ExitCode::from(2)
        }
        Err(Error::Failure(msg)) => {
            eprintln!("{msg}");
            ExitCode::from(1)
        }
    }
}

enum Error {
    Usage(String),
    Failure(String),
}

fn run() -> Result<u8, Error> {
    let mut args = std::env::args().skip(1);
    let Some(cmd) = args.next() else {
        return Err(Error::Usage(usage()));
    };
    match cmd.as_str() {
        "cards" => cmd_cards(args.collect()).map(|()| 0),
        "validate" => cmd_validate(args.collect()).map(|()| 0),
        "sessions" => cmd_sessions(args.collect()).map(|()| 0),
        "run" => cmd_run(args.collect()),
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            Ok(0)
        }
        other => Err(Error::Usage(format!("unknown command: {other}\n\n{USAGE}"))),
    }
}

const USAGE: &str = "\
Usage: caih <command> [options]

Commands:
  cards     List harness cards (text table, or JSON with --json)
  validate  Load and validate harness cards
  run       Start one launch from its card (see `caih run --help`)
  sessions  Record and inspect session lifecycle (see `caih sessions --help`)

Options:
  --cards-dir <DIR>  Directory of harness card TOML files
  --json             Emit JSON (cards command only)
  -h, --help         Show this help
";

const SESSIONS_USAGE: &str = "\
Usage: caih sessions <subcommand> [options]

Subcommands:
  list       One line per current session: id harness launch state updated_at
             (JSON array with --json)
  declare    Append a new session in state `declared`
  set-state  Append a new state for an existing session

Options:
  --sessions-file <FILE>  Journal file (default: $CAIH_SESSIONS_FILE, else ./sessions.jsonl)
  --cards-dir <DIR>       Directory of harness card TOML files
  --json                  Emit JSON (list only)
  --id <ID>               Session id (declare, set-state)
  --harness <H>           Harness card name (declare)
  --launch <L>            Launch id on that card (declare)
  --order-id <OID>        Optional order id (declare)
  --note <TEXT>           Optional note, at most 120 chars (declare)
  --state <STATE>         New state (set-state)
";

const RUN_USAGE: &str = "\
Usage: caih run HARNESS LAUNCH --dir DIR --brief FILE (--cage PROGRAM | --no-cage)
              [--model M] [--timeout SECS] [--cards-dir DIR] [--json]

Start one launch of a harness card in DIR with FILE as its brief. Without
--cards-dir the cards built into the program are used. A launch that needs a
cage (confinement or a sandbox profile) is refused with --no-cage, and a
remote launch is always refused. --timeout may only shorten the launch's
own timeout. Exit codes: 0 harness ended 0 with no error in its answer,
1 the harness failed or its answer is an error, 2 nothing was started,
124 time limit, 130/143 interrupted.
";

fn usage() -> String {
    USAGE.to_string()
}

struct CardsOpts {
    cards_dir: Option<PathBuf>,
    json: bool,
}

fn parse_cards_opts(args: Vec<String>, allow_json: bool) -> Result<CardsOpts, Error> {
    let mut cards_dir = None;
    let mut json = false;
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--json" if allow_json => json = true,
            "--json" => {
                return Err(Error::Usage(format!("unknown option: --json\n\n{USAGE}")));
            }
            "--cards-dir" => {
                let Some(val) = it.next() else {
                    return Err(Error::Usage("--cards-dir requires a value".to_string()));
                };
                cards_dir = Some(PathBuf::from(val));
            }
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            other if other.starts_with("--cards-dir=") => {
                let val = other.trim_start_matches("--cards-dir=");
                if val.is_empty() {
                    return Err(Error::Usage("--cards-dir requires a value".to_string()));
                }
                cards_dir = Some(PathBuf::from(val));
            }
            other => {
                return Err(Error::Usage(format!("unknown option: {other}\n\n{USAGE}")));
            }
        }
    }
    Ok(CardsOpts { cards_dir, json })
}

fn resolve_cards_dir(explicit: Option<PathBuf>) -> Result<PathBuf, Error> {
    if let Some(dir) = explicit {
        if dir.is_dir() {
            return Ok(dir);
        }
        return Err(Error::Failure(format!(
            "cards directory not found: {}",
            dir.display()
        )));
    }
    if let Ok(env_dir) = std::env::var("CAIH_CARDS_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            let dir = PathBuf::from(trimmed);
            if dir.is_dir() {
                return Ok(dir);
            }
            return Err(Error::Failure(format!(
                "cards directory not found: {}",
                dir.display()
            )));
        }
    }
    let dir = PathBuf::from("./cards");
    if dir.is_dir() {
        return Ok(dir);
    }
    Err(Error::Failure(
        "cards directory not found (tried --cards-dir, $CAIH_CARDS_DIR, ./cards)".to_string(),
    ))
}

fn cmd_cards(args: Vec<String>) -> Result<(), Error> {
    let opts = parse_cards_opts(args, true)?;
    let dir = resolve_cards_dir(opts.cards_dir)?;
    let cards = load_cards(&dir).map_err(|e| Error::Failure(format!("{e:#}")))?;
    if opts.json {
        let stdout = io::stdout();
        let mut out = io::BufWriter::new(stdout.lock());
        serde_json::to_writer_pretty(&mut out, &cards)
            .map_err(|e| Error::Failure(format!("serialize cards: {e}")))?;
        out.write_all(b"\n")
            .map_err(|e| Error::Failure(format!("write cards: {e}")))?;
        out.flush()
            .map_err(|e| Error::Failure(format!("flush cards: {e}")))?;
        return Ok(());
    }
    let rows: Vec<Vec<String>> = cards
        .iter()
        .map(|c| {
            vec![
                c.harness.clone(),
                c.binary.clone(),
                c.model_flag.clone(),
                c.quota_reading.clone(),
            ]
        })
        .collect();
    print!(
        "{}",
        render_table(&["harness", "binary", "model_flag", "quota_reading"], &rows)
    );
    Ok(())
}

fn cmd_validate(args: Vec<String>) -> Result<(), Error> {
    let opts = parse_cards_opts(args, false)?;
    let dir = resolve_cards_dir(opts.cards_dir)?;
    let cards = load_cards(&dir).map_err(|e| Error::Failure(format!("{e:#}")))?;
    println!("ok: {} cards", cards.len());
    Ok(())
}

#[derive(Default)]
struct SessionsOpts {
    sessions_file: Option<PathBuf>,
    cards_dir: Option<PathBuf>,
    json: bool,
    id: Option<String>,
    harness: Option<String>,
    launch: Option<String>,
    order_id: Option<String>,
    note: Option<String>,
    state: Option<String>,
}

fn parse_sessions_opts(args: Vec<String>) -> Result<SessionsOpts, Error> {
    let mut opts = SessionsOpts::default();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .ok_or_else(|| Error::Usage(format!("{name} requires a value")))
        };
        match arg.as_str() {
            "--json" => opts.json = true,
            "--sessions-file" => {
                opts.sessions_file = Some(PathBuf::from(value("--sessions-file")?))
            }
            "--cards-dir" => opts.cards_dir = Some(PathBuf::from(value("--cards-dir")?)),
            "--id" => opts.id = Some(value("--id")?),
            "--harness" => opts.harness = Some(value("--harness")?),
            "--launch" => opts.launch = Some(value("--launch")?),
            "--order-id" => opts.order_id = Some(value("--order-id")?),
            "--note" => opts.note = Some(value("--note")?),
            "--state" => opts.state = Some(value("--state")?),
            "-h" | "--help" => {
                print!("{SESSIONS_USAGE}");
                std::process::exit(0);
            }
            other => {
                return Err(Error::Usage(format!(
                    "unknown option: {other}\n\n{SESSIONS_USAGE}"
                )));
            }
        }
    }
    Ok(opts)
}

fn resolve_sessions_file(explicit: Option<PathBuf>) -> PathBuf {
    if let Some(path) = explicit {
        return path;
    }
    if let Ok(env_file) = std::env::var("CAIH_SESSIONS_FILE") {
        let trimmed = env_file.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    PathBuf::from("./sessions.jsonl")
}

fn cmd_sessions(args: Vec<String>) -> Result<(), Error> {
    let mut args = args.into_iter();
    let Some(sub) = args.next() else {
        return Err(Error::Usage(SESSIONS_USAGE.to_string()));
    };
    let opts = parse_sessions_opts(args.collect())?;
    match sub.as_str() {
        "list" => cmd_sessions_list(opts),
        "declare" => cmd_sessions_declare(opts),
        "set-state" => cmd_sessions_set_state(opts),
        "-h" | "--help" => {
            print!("{SESSIONS_USAGE}");
            Ok(())
        }
        other => Err(Error::Usage(format!(
            "unknown sessions subcommand: {other}\n\n{SESSIONS_USAGE}"
        ))),
    }
}

fn open_registry(opts: &SessionsOpts) -> Result<SessionRegistry, Error> {
    let cards_dir = resolve_cards_dir(opts.cards_dir.clone())?;
    let file = resolve_sessions_file(opts.sessions_file.clone());
    SessionRegistry::open(&file, &cards_dir).map_err(|e| Error::Failure(format!("{e:#}")))
}

fn cmd_sessions_list(opts: SessionsOpts) -> Result<(), Error> {
    let reg = open_registry(&opts)?;
    let sessions = reg.list().map_err(|e| Error::Failure(format!("{e:#}")))?;
    if opts.json {
        println!(
            "{}",
            serde_json::to_string(&sessions)
                .map_err(|e| Error::Failure(format!("serialize sessions: {e}")))?
        );
        return Ok(());
    }
    for s in sessions {
        println!(
            "{} {} {} {} {}",
            s.id,
            s.harness,
            s.launch_id,
            s.state.as_str(),
            s.updated_at
        );
    }
    Ok(())
}

fn required<T>(val: Option<T>, flag: &str) -> Result<T, Error> {
    val.ok_or_else(|| Error::Usage(format!("{flag} is required")))
}

fn cmd_sessions_declare(opts: SessionsOpts) -> Result<(), Error> {
    let id = required(opts.id.clone(), "--id")?;
    let harness = required(opts.harness.clone(), "--harness")?;
    let launch_id = required(opts.launch.clone(), "--launch")?;
    if let Some(note) = &opts.note {
        validate_note(note).map_err(|e| Error::Failure(format!("{e:#}")))?;
    }
    let at = now_rfc3339().map_err(|e| Error::Failure(format!("{e:#}")))?;
    let reg = open_registry(&opts)?;
    let session = Session::declared(id, harness, launch_id, at, opts.order_id, opts.note);
    reg.append(&session)
        .map_err(|e| Error::Failure(format!("{e:#}")))?;
    Ok(())
}

fn cmd_sessions_set_state(opts: SessionsOpts) -> Result<(), Error> {
    let id = required(opts.id.clone(), "--id")?;
    let raw = required(opts.state.clone(), "--state")?;
    let Some(state) = SessionState::parse(&raw) else {
        return Err(Error::Usage(format!(
            "unknown state: {raw}\n\n{SESSIONS_USAGE}"
        )));
    };
    let reg = open_registry(&opts)?;
    let Some(prev) = reg
        .by_id(&id)
        .map_err(|e| Error::Failure(format!("{e:#}")))?
    else {
        return Err(Error::Failure(format!("unknown session: {id}")));
    };
    if !prev.state.can_transition_to(state) {
        return Err(Error::Failure(format!(
            "illegal transition {} -> {} for session {id}",
            prev.state.as_str(),
            state.as_str()
        )));
    }
    let at = now_rfc3339().map_err(|e| Error::Failure(format!("{e:#}")))?;
    let next = Session {
        state,
        updated_at: at,
        ..prev
    };
    reg.append(&next)
        .map_err(|e| Error::Failure(format!("{e:#}")))?;
    Ok(())
}

#[derive(Default)]
struct RunOpts {
    dir: Option<PathBuf>,
    brief: Option<PathBuf>,
    cage: Option<PathBuf>,
    no_cage: bool,
    model: Option<String>,
    timeout_secs: Option<u64>,
    cards_dir: Option<PathBuf>,
    json: bool,
    positional: Vec<String>,
}

fn parse_run_opts(args: Vec<String>) -> Result<RunOpts, Error> {
    let mut opts = RunOpts::default();
    let mut it = args.into_iter();
    // A value option takes the rest of its own argument after `=`, else the next one.
    fn take(
        it: &mut std::vec::IntoIter<String>,
        inline: Option<String>,
        name: &str,
    ) -> Result<String, Error> {
        match inline {
            Some(val) if !val.is_empty() => Ok(val),
            Some(_) => Err(Error::Usage(format!("{name} requires a value"))),
            None => it
                .next()
                .ok_or_else(|| Error::Usage(format!("{name} requires a value"))),
        }
    }
    while let Some(arg) = it.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((head, val)) if head.starts_with("--") => (head.to_owned(), Some(val.to_owned())),
            _ => (arg.clone(), None),
        };
        match name.as_str() {
            "--dir" => {
                opts.dir = Some(PathBuf::from(take(&mut it, inline, "--dir")?));
            }
            "--brief" => {
                opts.brief = Some(PathBuf::from(take(&mut it, inline, "--brief")?));
            }
            "--cage" => {
                opts.cage = Some(PathBuf::from(take(&mut it, inline, "--cage")?));
            }
            "--model" => {
                opts.model = Some(take(&mut it, inline, "--model")?);
            }
            "--timeout" => {
                let val = take(&mut it, inline, "--timeout")?;
                opts.timeout_secs = Some(val.parse::<u64>().map_err(|_| {
                    Error::Usage("--timeout must be a whole number of seconds".to_string())
                })?);
            }
            "--cards-dir" => {
                opts.cards_dir = Some(PathBuf::from(take(&mut it, inline, "--cards-dir")?));
            }
            "--no-cage" => {
                if inline.is_some() {
                    return Err(Error::Usage("--no-cage takes no value".to_string()));
                }
                opts.no_cage = true;
            }
            "--json" => {
                if inline.is_some() {
                    return Err(Error::Usage("--json takes no value".to_string()));
                }
                opts.json = true;
            }
            "-h" | "--help" => {
                print!("{RUN_USAGE}");
                std::process::exit(0);
            }
            other if other.starts_with('-') => {
                return Err(Error::Usage(format!(
                    "unknown option: {other}\n\n{RUN_USAGE}"
                )));
            }
            _ => opts.positional.push(arg),
        }
    }
    Ok(opts)
}

fn shown(value: Option<u64>) -> String {
    value.map_or_else(|| "-".to_owned(), |n| n.to_string())
}

/// Thin command line around [`caih::run_launch`]: parse, load the cards, print, exit.
fn cmd_run(args: Vec<String>) -> Result<u8, Error> {
    let opts = parse_run_opts(args)?;
    if opts.positional.len() != 2 {
        return Err(Error::Usage(format!(
            "usage: caih run HARNESS LAUNCH --dir DIR --brief FILE (--cage PROGRAM | --no-cage)\n\n{RUN_USAGE}"
        )));
    }
    let dir = required(opts.dir.clone(), "--dir")?;
    let brief = required(opts.brief.clone(), "--brief")?;
    // A card that will not load starts nothing: exit 2, like every other refusal here.
    let cards = match &opts.cards_dir {
        Some(dir) => caih::load_cards(dir),
        None => caih::embedded_cards(),
    }
    .map_err(|e| Error::Usage(format!("{e:#}")))?;
    let request = caih::LaunchRequest {
        harness: opts.positional[0].clone(),
        launch: opts.positional[1].clone(),
        dir,
        brief,
        model: opts.model.clone(),
        timeout_secs: opts.timeout_secs,
        cage: opts.cage.clone(),
        no_cage: opts.no_cage,
    };
    let result = caih::run_launch(&cards, &request).map_err(|e| Error::Usage(e.to_string()))?;

    if opts.json {
        let error_kind = match result.error {
            Some(error) => serde_json::to_value(error.kind).unwrap_or(serde_json::Value::Null),
            None => serde_json::Value::Null,
        };
        let object = serde_json::json!({
            "harness": result.harness,
            "launch": result.launch,
            "model": result.model,
            "session_id": result.session_id,
            "answer": result.answer,
            "tokens_in": result.tokens_in,
            "tokens_out": result.tokens_out,
            "tokens_cached": result.tokens_cached,
            "cost": result.cost,
            "seconds": result.seconds,
            "exit_code": result.exit_code,
            "error_kind": error_kind,
            "retry_after_secs": result.retry_after_secs,
            "stderr": result.stderr,
        });
        println!(
            "{}",
            serde_json::to_string(&object)
                .map_err(|e| Error::Failure(format!("serialize run result: {e}")))?
        );
        return Ok(u8::try_from(result.result_code).unwrap_or(1));
    }

    if let Some(answer) = &result.answer {
        print!("{answer}");
        if !answer.is_empty() && !answer.ends_with('\n') {
            println!();
        }
        io::stdout()
            .flush()
            .map_err(|e| Error::Failure(format!("write answer: {e}")))?;
    }
    if let Some(reason) = &result.stderr {
        eprintln!("{}", reason.trim_end());
    }
    let cost = result
        .cost
        .map_or_else(|| "-".to_owned(), |c| c.to_string());
    eprintln!(
        "tokens_in={} tokens_out={} tokens_cached={} cost={} seconds={:.3}",
        shown(result.tokens_in),
        shown(result.tokens_out),
        shown(result.tokens_cached),
        cost,
        result.seconds
    );
    Ok(u8::try_from(result.result_code).unwrap_or(1))
}

/// Byte-compatible with `cai`'s table::render: left-aligned columns separated by two spaces,
/// trailing spaces trimmed per line, final newline.
fn render_table(header: &[&str], rows: &[Vec<String>]) -> String {
    let cols = header.len();
    let mut width: Vec<usize> = header.iter().map(|h| h.chars().count()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate().take(cols) {
            width[i] = width[i].max(cell.chars().count());
        }
    }
    let mut out = String::new();
    let mut line = |cells: Vec<&str>| {
        let mut s = String::new();
        for (i, cell) in cells.iter().enumerate() {
            if i > 0 {
                s.push_str("  ");
            }
            s.push_str(cell);
            if i + 1 < cols {
                for _ in cell.chars().count()..width[i] {
                    s.push(' ');
                }
            }
        }
        out.push_str(s.trim_end());
        out.push('\n');
    };
    line(header.to_vec());
    for row in rows {
        line(row.iter().map(String::as_str).collect());
    }
    out
}
