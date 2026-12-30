# clcd: Claude Code

`clcd` runs Claude Code against another model endpoint. It is one program with the
providers as data, called by four names (symlinks):

| Name | Endpoint | Cards |
|---|---|---|
| `claude-go` | opencode Go | `cards/claude-go.toml` |
| `claude-free` | a provider's free tier (`modelscope`, `longcat`) | `cards/claude-free.toml` |
| `claude-fla` | a FreeLLMAPI pool | `cards/claude-fla.toml` |
| `claude-local` | a server of your own (llama.cpp, LiteLLM, vLLM: whatever speaks the Anthropic Messages API) | `cards/claude-local.toml` |

    claude-go [--name WORKER] [--model ID] -- -p "task"
    claude-free [--provider P] [--name WORKER] [--model ID] -- -p "task"
    claude-fla [--name WORKER] [--model ID] -- -p "task"
    claude-fla models
    claude-local [--name WORKER] --model ID -- -p "task"
    claude-local models
    claude-go usage                 # what is left of the plan: window, percent, reset; no model call
    claude-go check                 # fails, saying why, when the plan is too low to start

Any of the four with `ask` as its first word starts no Claude Code: one question goes in, one answer comes back,
with the same key, address and plan check. The model gets the question and the files alone, not the some 12,000
tokens of instructions and tools that a harness sends along, so it answers in seconds and small free models can
answer at all. It has no tools: it reads nothing but what is sent and writes no files. The call is made by
[`caig`](https://git.corbet.ch/corbet-ai/caig) (on PATH, or named in `CLCD_CAIG`); everything after `--provider` and
`--model` goes to `caig ask`.

    echo "Which of these are vegetables?" | claude-fla ask --model auto --inputs notes/

Each worker name has its own Claude config directory. Needs `claude` on PATH;
all four need `jq`, all but `claude-free` also `curl` and `python3`.
Every start writes into that directory's `settings.json` that commits and pull requests carry no AI attribution.

## What may not leave the house

`claude-local` asks a server you run yourself. Its address and key come from the settings, and it guesses no model:
`claude-local models` lists what there is. A server that loads models on demand is silent while it does; `ask` waits
90 seconds for a sign of life unless `--silent-secs` says longer. Tried with LiteLLM in front of llama.cpp: `ask`
works; Claude Code broke off with error 400 once a tool had answered.

That the server is yours keeps the words in the house only as long as the model has no other way out. Claude Code
gives it tools, so run it in the [cage](../cage/README.md) with `reach=(<the server>)` and `only=1`: then it reaches
that server and nothing else.

## The OpenCode Go plan is not overrun

When the plan is used up, the provider's console can go on with money from the account's balance, without an
error. A request cannot ask it not to. So `claude-go` itself starts nothing when a window has less left than its
reserve, or when what is left cannot be read. There is no option to go on anyway.

| Window | Kept in reserve | Variable |
|---|---|---|
| 5 hour | 10 % | `CLAUDE_GO_RESERVE_5H` |
| week | 3 % | `CLAUDE_GO_RESERVE_WEEK` |
| month | 3 % | `CLAUDE_GO_RESERVE_MONTH` |

An empty window always refuses. A reading is tried three times; after that a saved one stands in if it is at most
10 minutes old and every window in it has 30 % left.

While a worker runs, a `PreToolUse` hook in its own `settings.json` asks again before a tool call (a reading up to
a minute old will do) and stops the turn when the plan got too low. Limits of this:

- A request already under way, or an answer without tool calls, can still cross a limit. The reserve only makes
  that unlikely; only the console's own switch makes it impossible.
- `--safe-mode` and `--bare` of Claude Code leave hooks out, and so may a second `--settings` of your own. The
  check at the start still applies.
- The hook needs `curl`, `python3`, `jq` and the network where the worker runs.

## Settings

Set a variable, or `<variable>_COMMAND` to a command that prints the value, in the
environment or in `~/.config/caih/clcd.sh` (or the file `CLCD_SETTINGS` names).
The file is a shell file; write `: "${NAME:=value}"` so that the environment wins.

| Variable | For |
|---|---|
| `CLAUDE_GO_KEY` | `claude-go` |
| `CLAUDE_GO_RESERVE_5H`, `_WEEK`, `_MONTH` | `claude-go`: percent left that is not used (above) |
| `CLAUDE_GO_USAGE_URL` | `claude-go`: where the plan is read |
| `CLAUDE_FREE_MODELSCOPE_KEY` | `claude-free --provider modelscope` |
| `CLAUDE_FREE_LONGCAT_KEY`, `CLAUDE_FREE_LONGCAT_URL` | `claude-free --provider longcat` |
| `FLA_BASE_URL` | `claude-fla`: the address of the pool |
| `CLAUDE_FLA_KEY` | `claude-fla`: the pool's key for models. In a cage hand in this and never the login |
| `CLAUDE_FLA_EMAIL`, `CLAUDE_FLA_PASSWORD` | `claude-fla`: the pool's admin login, asked for only where no key is set |
| `CLAUDE_LOCAL_URL`, `CLAUDE_LOCAL_KEY` | `claude-local`: the address of the server, without `/v1`, and its key (any word where it asks for none) |
| `CLCD_CAIG` | `ask`: the program `caig`, where it is not on PATH |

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
