# cgmn: Gemini

Gemini is started with `caih run`, from its card `cards/agy.toml` (the
Antigravity CLI, harness `agy`). There is no starter program of its own; what
a Gemini run needs beyond the card is the OAuth token below, shown to the
cage read-only.

## Starting a run

    caih run agy agy-neon --dir DIR --brief FILE --cage /absolute/path/to/cage
    caih run agy agy-neon --dir DIR --brief FILE --no-cage

`DIR` is the directory the run works in and must already exist; `FILE` is the
brief. Every Gemini launch takes its brief as a file argument, so `caih run`
copies it into `DIR` as `brief.md` and the launch's prompt names that path;
a different `brief.md` already in `DIR` refuses the run. The model is fixed
in each launch's arguments, so no `--model` is needed. Add `--json` for one
JSON object with the answer, tokens, cost and time instead of the plain
output, and `--timeout SECS` to shorten a launch's own timeout.

The launches of `cards/agy.toml`:

| Launch | Model in the launch's arguments | Brief | Output | Timeout (s) |
|---|---|---|---|---|
| `agy-neon-team` | `gemini-pro-orchestrator-neon` | file-arg | agy-json | 2700 |
| `agy-carbon-team` | `gemini-pro-orchestrator` | file-arg | agy-json | 2700 |
| `agy-neon` | `gemini-4-neon-medium` | file-arg | agy-json | 2700 |
| `agy-neon-low` | `gemini-4-neon-low` | file-arg | agy-json | 2700 |
| `agy-neon-high` | `gemini-4-neon-high` | file-arg | agy-json | 2700 |
| `agy-neon-xhigh` | `gemini-4-neon-xhigh` | file-arg | agy-json | 2700 |
| `agy-hydrogen-low` | `gemini-4-hydrogen-low` | file-arg | agy-json | 2700 |
| `agy-hydrogen` | `gemini-4-hydrogen-medium` | file-arg | agy-json | 2700 |
| `agy-hydrogen-high` | `gemini-4-hydrogen-high` | file-arg | agy-json | 2700 |
| `agy-hydrogen-xhigh` | `gemini-4-hydrogen-xhigh` | file-arg | agy-json | 2700 |
| `agy-carbon-low` | `gemini-4-carbon-low` | file-arg | agy-json | 2700 |
| `agy-carbon-medium` | `gemini-4-carbon-medium` | file-arg | agy-json | 2700 |
| `agy-carbon-high` | `gemini-4-carbon-high` | file-arg | agy-json | 2700 |
| `agy-helium-low` | `gemini-helium-low` | file-arg | agy-json | 2700 |
| `agy-helium-medium` | `gemini-helium-medium` | file-arg | agy-json | 2700 |
| `agy-helium-high` | `gemini-helium-high` | file-arg | agy-json | 2700 |
| `agy-helium-xhigh` | `gemini-helium-xhigh` | file-arg | agy-json | 2700 |
| `agy-claude-sonnet-low` | `claude-sonnet-5-5-low` | file-arg | agy-json | 2700 |
| `agy-claude-sonnet` | `claude-sonnet-5-5-medium` | file-arg | agy-json | 2700 |
| `agy-claude-opus-low` | `claude-opus-5-5-low` | file-arg | agy-json | 2700 |
| `agy-claude-opus-medium` | `claude-opus-5-5-medium` | file-arg | agy-json | 2700 |
| `agy-claude-opus` | `claude-opus-5-5-high` | file-arg | agy-json | 2700 |
| `agy-claude-sonnet-high` | `claude-sonnet-5-5-high` | file-arg | agy-json | 2700 |

No Gemini launch declares confinement or a sandbox profile, so `--no-cage`
is allowed for all of them.

## The cage settings file

The Antigravity CLI signs in with an OAuth token file. Install the example
[`cage.sh`](cage.sh) as `~/.config/caih/cage/agy.sh` (or
`$XDG_CONFIG_HOME/caih/cage/agy.sh`); it shows the token read-only and
nothing else.

Offline tests: `cargo test --locked --test cage_settings`.
