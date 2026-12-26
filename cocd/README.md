# cocd: opencode

`opencode-run <title> <workdir> <brief-file> [max-attempts]` runs one opencode task,
continues the same session on the next call with the same title and directory, and
retries after capacity errors and startup hangs. Card: `cards/opencode.toml`.

Logs: `OPENCODE_RUN_LOG_DIR` (default `~/.local/state/opencode-run`). Settings may
be set in the shell file `COCD_SETTINGS` (default `~/.config/caih/cocd.sh`).
Offline tests: `bash cocd/test-watchdog.sh`, `bash cocd/test-run.sh`.
