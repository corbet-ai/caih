# cocd: opencode

`opencode-run <title> <workdir> <brief-file> [max-attempts]` runs one opencode task,
continues the same session on the next call with the same title and directory, and
retries after capacity errors and startup hangs. Card: `cards/opencode.toml`.

Before each attempt on an `opencode-go/` model it runs `claude-go check` ([clcd](../clcd/README.md): same
reserves and settings), with the `claude-go` beside it or on `PATH`; refused or not found, it logs why and exits 1.
It reads the plan of the key `claude-go` uses, so that has to be the plan opencode uses. A running attempt is not
watched. `opencode/` models are paid per request and are refused, except the free ones, whose names end in `-free`.

Logs: `OPENCODE_RUN_LOG_DIR` (default `~/.local/state/opencode-run`). Settings may
be set in the shell file `COCD_SETTINGS` (default `~/.config/caih/cocd.sh`).
Offline tests: `bash cocd/test-watchdog.sh`, `bash cocd/test-run.sh`.
