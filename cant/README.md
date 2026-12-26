# cant: Anthropic API with a spending cap

Cards: none yet names it.

## creditrun

Runs one headless worker through the Claude Agent SDK, billed to an Anthropic API key, with an optional
spending cap (`--max-usd`).

    creditrun [--model haiku|sonnet|opus] [--cwd DIR] [--name NAME] [--org NAME] [--max-usd N] [--cache-ttl 5m|1h] BRIEF_FILE

| Option | Default | Meaning |
|--------|---------|---------|
| `--model` | `sonnet` | `claude-haiku-5-5`, `claude-sonnet-5-5`, `claude-opus-5-5` |
| `--cwd` | `$CREDITRUN_CWD`, else `cwd` of the settings file, else the current directory | working directory of the worker (project settings load from here) |
| `--name` | brief stem + timestamp | run name; letters, digits, `.`, `_`, `-` |
| `--org` | `default_org` of the settings file, else `default` | row of the settings file (below); a key for a whole organization needs its `workspace`, sent as the header `anthropic-workspace-id` |
| `--max-usd` | none | a number above 0 (else exit 2), given to the SDK as `max_budget_usd`. The cap is an estimate that the SDK checks between turns, so a run can pass it; then it ends with `error_max_budget_usd` or an overshoot line, exit 1 |
| `--cache-ttl` | `5m` (or `$CREDITRUN_CACHE_TTL`) | prompt-cache lifetime. `1h` sets `CLAUDE_CODE_PROMPT_CACHE_TTL` and `CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL` in the worker (Claude Code 2.1.242 or later) |

- Worker: all built-in tools (Claude Code preset), `bypassPermissions`, user + project + local settings loaded.
- Key: taken at start from the user's command or variable, passed only as `ANTHROPIC_API_KEY` in the SDK child process environment; never printed, never on disk (log lines are scrubbed of it). The init message must report `apiKeySource=ANTHROPIC_API_KEY`; anything else aborts the run before a request is made, so the subscription login is never billed.
- Output: final result text on stdout; every SDK message as JSON lines in `~/.local/state/creditrun/<name>.jsonl`; one summary line on stderr: `creditrun: <name> model=<id> cost_usd=<total> turns=<n> exit=<ok|error>`. Exit 0 = ok, 1 = run or result error, 2 = usage.
- Environment: Python venv under `~/.local/share/creditrun/venv` (`claude-agent-sdk`, which bundles the Claude Code binary); the wrapper creates it with `uv` when missing. `CREDITRUN_ENV` moves it.
- Cost is the SDK's estimate (`total_cost_usd`), not the invoice.
- Cache line: before the summary line, stderr carries `creditrun: <name> cache ttl=<5m|1h> read_share=<x> read=<n> write_5m=<n> write_1h=<n> fresh=<n> out=<n>` (summed over every model of the run; a `WARNING` is added when 1h was asked for and only 5m writes arrived). The summary line is unchanged, so `cost_usd=` parsers keep working.
- When to use `--cache-ttl 1h`: the 5-minute cache is read free of any write price while a worker keeps working, but a tool call that runs longer than five minutes (a CI wait, a queue, a build) lets it expire and the next turn re-writes the whole context at the write price. The hour costs 60 percent more per write, so it pays only for runs that wait; keep the default for runs that do not.
- Test: `~/.local/share/creditrun/venv/bin/python -I cant/creditrun.test.py` (no network, no key).
- Audit: `python3 -I cant/cacheaudit.py YYYY-MM-DD` reads the day's logs and transcripts and prints the cache use per run, the expiries by cause and by the long call that preceded them, and what `--cache-ttl 1h` or shorter waits would have saved (read-only).

## Settings

The key comes from `CREDITRUN_KEY` or `CREDITRUN_KEY_COMMAND`, which win, or else from the file
`~/.config/caih/cant.toml` (or `CANT_SETTINGS`), which is refused when a key stands in it:

```toml
default_org = "work"
cwd = "~/work"

[orgs.work]
key_command = "pass show anthropic/api-key"
# workspace = "wrkspc_..."
```
