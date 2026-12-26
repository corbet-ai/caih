# cage: run one harness locked in

    cage DIR HARNESS [ARGUMENT...]

The harness can write `DIR` and nothing else that lasts. The system is read-only; the home
directory, `/tmp` and `/run` are empty; of the caller's variables only `PATH`, `HOME`, `LANG`,
`LC_ALL`, `TZ` and `TERM` are left. The exit status is that of the harness; 125 and 127 come from
the cage itself. Linux, needs `bwrap`.

What a harness needs beyond that stands in `~/.config/caih/cage/<harness>.sh` (`CAGE_DIR` names
another folder), a shell file that runs outside the cage. A harness without one is refused.

    see=("$HOME/.local/share/tool")   # shown read-only
    write=("$HOME/.tool/login.json")  # shown writable; name a file, not a tree
    pass=(TOOL_KEY)                   # variables handed in
    TOOL_KEY=$(pass show tool)

What it does not hold:

- **The network is open.** Whatever this machine can reach without a password, the model can reach too.
- What is handed in with `pass`, `see` or `write` is in the model's hands: give it the one key it needs.
- Where a container forbids a fresh `/proc`, the harness sees the names and arguments of other processes. It
  cannot stop them or read their variables.

Offline test: `bash cage/test-cage.sh`.
