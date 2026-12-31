# caih: Harnesses

Letter `h` of `corbet-ai`: harnesses and sessions. This repository holds the
`caih` crate and the `caih` binary: harness cards (`cards/*.toml`), safe
subprocess execution, structured error classification, strict output parsing,
and a session registry over the harness cards.

The crate is consumed by `corbet-ai/cai`. That repository's own `h/` copy is
deleted by slice 04 once a release exists; until then the two copies coexist
deliberately.

## Launchers and workers

The programs the cards start, and their neighbours, live in folders of their own:

| Folder | What it holds |
|---|---|
| [`clcd/`](clcd/README.md) | Claude Code: `claude-go`, `claude-free`, `claude-fla`, `claude-local`; with `ask` a single question without it |
| [`cocd/`](cocd/README.md) | opencode: `opencode-run` |
| [`cant/`](cant/README.md) | Anthropic API with a spending cap: `creditrun` |
| [`caig/`](caig/README.md) | a text spoken aloud by the Gemini API: `caig-order` |
| [`cstt/`](cstt/README.md) | recordings to text on this machine: `cstt-order` |
| [`sessions/`](sessions/README.md) | `chat-export` |
| [`cage/`](cage/README.md) | `cage`: run one harness so that it writes one directory only |
| [`ccdx/`](ccdx/README.md), [`cgmn/`](cgmn/README.md) | Codex and Gemini, started with `caih run` (cage settings examples) |
| [`cgrk/`](cgrk/README.md) | Grok: empty today |

They are not part of the `caih` crate or its release.

## Errors

`ErrorInfo` is a fixed `kind` with optional numbers: `exit_code`, `length` (of
output that could not be parsed), `http_status` and `retry_after_secs`. It holds
no free text. The kind `unsupported` means we refused to send the request and
the provider never saw it. The new fields are absent from older records, which
stay readable, and a reader built before them ignores them.

A kind this version does not know is read as `other`: a plain name is kept and
written back (otherwise `other`), and the file is not refused. A reader built before that refuses a
whole file at one kind it does not know, `unsupported` included. `parse` does not fill `http_status` or the error's
`retry_after_secs`: a parsed retry delay is in `Parsed.retry_after_secs`.

## A command's process group

A run ends with the process group of its command. `group_runs(pgid)` says whether
a process of a group still runs, for a tool that holds something for as long as
one does. Processes that have ended and were not collected do not count; where the
process table cannot tell, the group runs.

## The servers' variables

`cait render` names, by server id, the variables each server needs
(`requires_env`). Before a launcher starts a harness that is handed servers,
`required_env` looks every one up in the launcher's own environment and returns
the entries for `Spec.env`: those variables (except `PATH`) and no other, on top
of the minimal environment. A variable that is not set, is empty, is not text or is removed by
the launch is refused by server and name, never with a value, and the launcher
starts nothing, records `ErrorInfo::from(&missing)` (kind `unsupported`) and
exits 2. Printing a `Spec` shows the names of its variables
only. `claude` hands its environment on to its servers (tried with 2.1.354);
with `--safe-mode`, which the confined launches set, it starts none.

## Binary

`caih` is a thin front end over the library: `cards`, `validate` and `sessions`
only inspect, while `run` starts one launch from its card.

```
caih cards [--cards-dir DIR] [--json]
caih validate [--cards-dir DIR]
caih sessions list      [--sessions-file FILE] [--cards-dir DIR] [--json]
caih sessions declare   --id ID --harness H --launch L [--order-id OID] [--note TEXT]
                        [--sessions-file FILE] [--cards-dir DIR]
caih sessions set-state --id ID --state STATE [--sessions-file FILE] [--cards-dir DIR]
caih run HARNESS LAUNCH --dir DIR --brief FILE (--cage PROGRAM | --no-cage)
       [--model M] [--timeout SECS] [--cards-dir DIR] [--json]
```

`cards` prints a table (`harness  binary  model_flag  quota_reading`, one line
per card). `--json` emits the card array as JSON (the same shape `load_cards`
returns). `validate` loads and validates the cards and prints `ok: N cards`.
A launch's `brief_via` is `stdin` or `file-arg`: the text of a brief never
appears in the arguments, and any other value fails to load.

`run` starts one launch from its card. It reads the cards from `--cards-dir`,
else the built-in ones; `--dir` must exist and becomes the harness's working
directory, and `--brief` must be a regular file. A `stdin` brief is given on
the harness's stdin; a `file-arg` brief is copied into the directory as
`brief.md` (a different file already there refuses the run), because a cage
shows nothing outside the directory. `{model}` in the launch's arguments
needs `--model`, and any other placeholder left over refuses the run with
nothing started. Exactly one of `--cage PROGRAM` (an absolute path; the
harness runs as `PROGRAM DIR argv...`) and `--no-cage` is required; a launch
with `confinement` or `sandbox_profile` is refused with `--no-cage`, and a
remote launch is always refused. `--timeout` may only shorten the launch's
own `timeout_secs`. Without `--json` the answer goes to stdout and one line
of tokens, cost and time to stderr; with `--json` one object reports
harness, launch, model, session id, answer, tokens in/out/cached, cost,
seconds, the harness's exit code, error kind and retry time, with `null` for
whatever the harness did not report. Exit codes: 0 only when the harness
ended 0 and its parsed answer has no error, 1 when it failed or its answer
is an error, 2 when nothing was started, 124 on the time limit and 130/143
when interrupted.

    caih run codex codex-astra --dir ./work --brief ./brief.md --cage /absolute/path/to/cage --model MODEL

A launch may declare `confinement`: `read-only` (read and search the workspace,
nothing else) or `workspace` (edit in the workspace and run cargo, ls, cat and
the git commands that record work there). Both leave out the account's settings, hooks, plugins, memory and MCP
servers. No `confinement` means the launch is not confined. `claude` declares
both forms (`claude-read-only`, `claude-workspace`); no other card does yet. A
confined launch that switches the permission checks off fails to load; no other
flag is checked at load.

What holds, tried with `claude` 2.1.354 by `tests/confinement.rs`:

- The file tools (read, search, edit, write) of both forms neither read nor
  write outside the workspace, also through a symlink.
- `read-only` has no shell.
- In `workspace` ls, cat and the plain file commands (cp, mv, rm, mkdir, ...) and
  redirections that name a place outside are refused. This does not extend to
  cargo.
- git may only add, commit with a message, remove, restore and continue a
  rebase onto `origin/main`, beside what the harness lets read without a rule
  (status, diff, log). An alias, a push in any spelling, `send-pack` and
  `log --output` are refused. There is no rule for `git mv`, which moves a file
  into `.git`; neither the file tools nor `mv` write there.

What the tool rules do **not** hold: `workspace` is not a sandbox. cargo takes
any path as an argument (`cargo new` writes outside) and runs any command a
build script or test of the repository holds, git among them, which reads and
writes whatever the account can and reaches the network. Besides git, cargo, ls
and cat, accepting edits also lets touch, mkdir and rm run inside the workspace.
`git add`, `rm`, `restore` and `commit` with `--pathspec-from-file=<file
outside>` print that file's first line in their error.

A confined launch also starts no MCP server, one named with `--mcp-config`
included (`--safe-mode`, tried with `claude` 2.1.354): do not order one with a
server.

That part is the operating system's. A launch names the sandbox it requires as
`sandbox_profile` (`builder` or `reviewer`), around the whole session:
`claude-workspace` names `builder`, `claude-read-only` names `reviewer`. The card
only names it. A caller provides the profile and refuses the launch where it
cannot; a `workspace` launch that names none fails to load.

Whoever prepares a workspace for it:

- removes the push address of the clone, and every credential in reach;
- puts the crate sources inside: `CARGO_HOME=<workspace>/.cargo-home`, filled
  with `cargo fetch --locked` and listed in `.git/info/exclude`. The harness's
  file tools cannot read the account's cargo home, and it is not opened. Two
  things follow: a search from the workspace root passes over the excluded
  directory (the worker has to name `.cargo-home`), and the worker can change
  those sources without git showing it, so whoever judges the work builds with a
  cargo home of their own.

`tests/confinement.rs` asks no model: a stand-in for the API on the same machine
orders the calls. Without a `claude` program its result line says `SKIPPED`, so
the release build needs none. With `CAIH_REQUIRE_CLAUDE=1` that is a failure;
run it so, on a machine that has `claude`, before a release tag is set.
`CAIH_CLAUDE_BIN` names the program.

In the library `load_cards` reads a directory and `embedded_cards` returns the
cards of this repository, compiled in.

Cards directory resolution: `--cards-dir`, then `$CAIH_CARDS_DIR`, then
`./cards` (`run` instead takes `--cards-dir`, else the built-in cards).
Exit codes: `0` success, `2` usage error, `1` load/validation failure.

What ran is read from the harness's output where it reports it: `claude-json`
gives the session id and the model (of several, the one with the most output
tokens), `opencode-json` the session id, `agy-json` and `text` neither. A value
that does not look like an identifier is dropped.

## Card schema

A card may name its schema, `schema = "major.minor"`; absent means `1.0`. A field
added to cards raises the minor number, a changed meaning the major one.

- A launcher (`load_cards`, `embedded_cards`) refuses every field it does not
  know.
- A reader that starts nothing uses `read_card(dir, harness)`: it reads that one
  file, so another card cannot stop it, passes over added fields and returns
  their full paths, one for each.
- Both refuse another major number, and a value they cannot understand.

The cards of this repository name no schema yet: a `caih` from before this reads
`schema` as an unknown field and refuses the card directory.

## Sessions

A session records which declared launch a worker used and how far it got. It is
data only: the registry never starts, attaches to, or stops a process.

A record (`Session`) holds `id`, `harness`, `launch_id`, `state`, `created_at`
and `updated_at` (RFC 3339 UTC), optional `order_id` (not empty), and an optional `note`
(at most 120 characters, no control characters). There is no path, host, key, or
secret field, by construction. `harness` and `launch_id` must name a launch on a
loaded card.

States and legal transitions:

```
declared    -> running | finished | failed
running     -> finished | failed | timed-out | interrupted
finished, failed, timed-out, interrupted   (terminal: accept nothing)
```

An illegal transition is a typed error; the journal is never silently rewritten.

The journal is a single appended JSON-lines file (one object per line, fsynced),
written and read through `cfrgl::journal` of the library letter `cidl`. Several
processes may write it: each append holds an exclusive lock on `<journal>.lock`
(an empty file beside the journal, which stays there) from the check of the last
state to the fsync, and reads hold it shared. `<journal>` is the file the path
resolves to, so a symlink and its target share one lock; hard links do not.

An append that fails leaves the journal as it was. A last line without a
newline is kept when it is a whole record. When it is not a whole JSON object
(the writer died mid-line), it was never acknowledged: reads ignore it, the
next append moves it to `<journal>.torn`, and both warn on standard error. Any
other broken line is an error.

`list` shows the latest state per id in file order; `declare` appends a new
`declared` record; `set-state` appends the next state when the transition is
legal. File resolution: `--sessions-file`, then `$CAIH_SESSIONS_FILE`, then
`./sessions.jsonl`. Cards resolve as above (`--cards-dir`, `$CAIH_CARDS_DIR`,
`./cards`).

Non-goals: no session herding, no terminal multiplexer or placement, and no
process control.

`append_record` appends one line of JSON to any other journal of this kind, with
the same lock, the same care for an unfinished last line and the same fsync.

## Release

`.ci/release.toml` declares one release, `caih-v<version>`: the library's package
for crates.io, which users of the library need to be packaged themselves, and the
`caih` binary (Linux x86_64, static musl) attached to the forge release.
`.ci/release-build.sh` builds both files; it is run by the `cidr` release flow
(never by hand for a real release cut). The library depends on `cfrgl`, so
`cfrgl` has to be on crates.io before the library can be packaged.

## Checks

- `cargo fmt --all -- --check`
- `cargo clippy --all-targets --locked -- -D warnings`
- `cargo test --locked`

`.ci/ccid.toml` declares the checks; the generated files in `.ci/jobs.json`
and `.forgejo/workflows/ci.yml` are rendered with `ccid render` and never
edited by hand.

Licensed `LGPL-3.0-only WITH LGPL-3.0-linking-exception`. See `LICENSE`.
