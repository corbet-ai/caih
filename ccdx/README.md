# ccdx: Codex

Codex is started with `caih run`, from its card `cards/codex.toml`. There is
no starter program of its own; what a Codex run needs beyond the card is the
login file below, shown to the cage with an empty refresh token.

## Starting a run

    caih run codex codex-astra --dir DIR --brief FILE --cage /absolute/path/to/cage --model MODEL
    caih run codex codex-astra --dir DIR --brief FILE --no-cage --model MODEL

`DIR` is the directory the run works in and must already exist; `FILE` is the
brief. The Codex launch takes its brief on stdin, so the brief text never
stands in the arguments and nothing is copied into `DIR`. `--model` is
required, because the launch names it with `{model}`. Add `--json` for one
JSON object with the answer, tokens, cost and time instead of the plain
output.

| Launch | `--model` | Brief | Output | Timeout (s) |
|---|---|---|---|---|
| `codex-astra` | required | stdin | text | 1800 |

`codex-astra` declares no confinement and no sandbox profile, so `--no-cage`
is allowed. The card is review only and marked rare: only the lead runs it,
and never for builds.

## The cage settings file

Codex signs in with `~/.codex/auth.json`. Its refresh token works only once,
so a run in the cage must never hold it: the settings file copies the login
file with an empty `.tokens.refresh_token` into a folder of its own, shows the copy
read-only and hands the folder in as `CODEX_HOME`. (Without the field Codex refuses
the file.) Install the example
[`cage.sh`](cage.sh) as `~/.config/caih/cage/codex.sh` (or
`$XDG_CONFIG_HOME/caih/cage/codex.sh`).

The copy (mode 0600) lies in one folder of mode 0700, `$XDG_RUNTIME_DIR/caih-codex`
(without that variable `~/.cache/caih-codex`), and is written anew for each run. The
original login file is never changed. When its access token has run out, start Codex once
outside the cage: that renews it.

Offline test with a fake home: `bash ccdx/test-cage.sh`.
