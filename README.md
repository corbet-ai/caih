# caih: Harnesses

Letter `h` of `corbet-ai`: harnesses and sessions. Currently this repository
holds the `cai-h` crate: harness cards (`cards/*.toml`), safe subprocess
execution, structured error classification, and strict output parsing.
Sessions land in a later slice.

The crate is consumed by `corbet-ai/cai`. That repository's own `h/` copy is
deleted by slice 04 once a release exists; until then the two copies coexist
deliberately.

## Checks

- `cargo fmt --all -- --check`
- `cargo clippy --all-targets --locked -- -D warnings`
- `cargo test --locked`

`.ci/ccid.toml` declares the checks; the generated files in `.ci/jobs.json`
and `.forgejo/workflows/ci.yml` are rendered with `ccid render` and never
edited by hand.

Licensed `LGPL-3.0-only WITH LGPL-3.0-linking-exception`. See `LICENSE`.
