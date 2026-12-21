use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use cai_h::load_cards;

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

Options:
  --cards-dir <DIR>  Directory of harness card TOML files
  --json             Emit JSON (cards command only)
  -h, --help         Show this help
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
