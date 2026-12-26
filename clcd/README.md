# clcd: Claude Code

`clcd` runs Claude Code against another model endpoint. It is one program with the
providers as data, called by three names (symlinks):

| Name | Endpoint | Cards |
|---|---|---|
| `claude-go` | opencode Go | `cards/claude-go.toml` |
| `claude-free` | a provider's free tier (`modelscope`, `longcat`) | `cards/claude-free.toml` |
| `claude-fla` | a FreeLLMAPI pool | `cards/claude-fla.toml` |

    claude-go [--name WORKER] [--model ID] -- -p "task"
    claude-free [--provider P] [--name WORKER] [--model ID] -- -p "task"
    claude-fla models
    claude-go usage                 # what is left of the plan: window, percent, reset; no model call

Each worker name has its own Claude config directory. Needs `claude` on PATH;
all three need `jq`, `claude-fla` also `curl` and `python3`.
Every start writes into that directory's `settings.json` that commits and pull requests carry no AI attribution.

## Settings

Set a variable, or `<variable>_COMMAND` to a command that prints the value, in the
environment or in `~/.config/caih/clcd.sh` (or the file `CLCD_SETTINGS` names).
The file is a shell file; write `: "${NAME:=value}"` so that the environment wins.

| Variable | For |
|---|---|
| `CLAUDE_GO_KEY` | `claude-go` |
| `CLAUDE_FREE_MODELSCOPE_KEY` | `claude-free --provider modelscope` |
| `CLAUDE_FREE_LONGCAT_KEY`, `CLAUDE_FREE_LONGCAT_URL` | `claude-free --provider longcat` |
| `FLA_BASE_URL`, `CLAUDE_FLA_EMAIL`, `CLAUDE_FLA_PASSWORD` | `claude-fla`: the pool and its admin login |

    : "${CLAUDE_GO_KEY_COMMAND:=pass show opencode-go}"

## A worker on another machine

    clcd meter [--claude CMD] <ssh-destination>
    clcd start [--claude CMD] [--model M] [--cwd DIR] [--max-util U] [--small] <ssh-destination> <brief-file> [-- <claude args>]

`meter` makes one tiny call with the Claude Code login of that machine and prints the
fullest window of its plan and when it resets. `start` reads the meter first: above `U`
(default 0.9) it starts nothing and exits 4, unless `--small` is given; at the limit it
never starts. `CMD` is the shell command that starts Claude Code there (default `CLCD_CLAUDE`,
else `claude`), for a machine with several logins: `--claude "env CLAUDE_CONFIG_DIR=<dir> claude"`. A worker cut off at the limit loses its context. Needs `ssh`, `python3`
and `base64` here, `bash`, `base64` and `claude` there.

Offline tests: `bash clcd/test-clcd.sh`, `bash clcd/test-remote.sh`.
