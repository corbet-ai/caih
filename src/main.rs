use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use cai_h::load_cards;
use cai_h::sessions::{Session, SessionRegistry, SessionState, now_rfc3339, validate_note};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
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

fn run() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let Some(cmd) = args.next() else {
        return Err(Error::Usage(usage()));
    };
    match cmd.as_str() {
        "cards" => cmd_cards(args.collect()),
        "validate" => cmd_validate(args.collect()),
        "sessions" => cmd_sessions(args.collect()),
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            Ok(())
        }
        other => Err(Error::Usage(format!("unknown command: {other}\n\n{USAGE}"))),
    }
}

const USAGE: &str = "\
Usage: caih <command> [options]

Commands:
  cards     List harness cards (text table, or JSON with --json)
  validate  Load and validate harness cards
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
