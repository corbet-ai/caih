# caih: Harnesses

Letter `h` of `corbet-ai`: harnesses and sessions. This repository holds the
`cai-h` crate and the `caih` binary: harness cards (`cards/*.toml`), safe
subprocess execution, structured error classification, and strict output
parsing. Sessions land in a later slice.

The crate is consumed by `corbet-ai/cai`. That repository's own `h/` copy is
deleted by slice 04 once a release exists; until then the two copies coexist
deliberately.

## Binary

`caih` is a thin inspector over the library (it never executes a harness).

```
caih cards [--cards-dir DIR] [--json]
caih validate [--cards-dir DIR]
```

`cards` prints a table (`harness  binary  model_flag  quota_reading`, one line
per card). `--json` emits the card array as JSON (the same shape `load_cards`
returns). `validate` loads and validates the cards and prints `ok: N cards`.

Cards directory resolution: `--cards-dir`, then `$CAIH_CARDS_DIR`, then
`./cards`. Exit codes: `0` success, `2` usage error, `1` load/validation
failure.

## Release

`.ci/release.toml` declares the `caih` binary release (Linux x86_64, musl).
`.ci/release-build.sh` builds the static release artifact; it is run by the
`cidr` release flow (never by hand for a real release cut).

## Checks

- `cargo fmt --all -- --check`
- `cargo clippy --all-targets --locked -- -D warnings`
- `cargo test --locked`

`.ci/ccid.toml` declares the checks; the generated files in `.ci/jobs.json`
and `.forgejo/workflows/ci.yml` are rendered with `ccid render` and never
edited by hand.

Licensed `LGPL-3.0-only WITH LGPL-3.0-linking-exception`. See `LICENSE`.
