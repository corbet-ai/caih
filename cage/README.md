# cage: run one harness locked in

    cage DIR HARNESS [ARGUMENT...]
    cage --list                       # the harnesses it has settings for, one per line; starts nothing

The harness can write `DIR` and nothing else that lasts. The system is read-only; the home
directory, `/tmp` and `/run` are empty but for the name service; of the caller's variables only
`PATH`, `HOME`, `LANG`, `LC_ALL`, `TZ` and `TERM` are left. It has a network of its own (IPv4) that
leads to the internet: nothing on this machine and no private network can be reached. When that
network cannot be made, the harness does not start. The exit status is that of the harness; 125 and
127 mostly come from the cage itself. Linux on x86_64 or aarch64, needs `bwrap`, `pasta`, `python3`,
`ip` and `nsenter`.

To know for sure whether the harness was started, name a file outside `DIR` in the variable `CAGE_REFUSAL`. When it was
not started, the reason is written there; otherwise the file is not touched. The harness sees neither the variable nor
the file, so it cannot pass its own failure off as a refusal.

What a harness needs beyond that stands in `~/.config/caih/cage/<harness>.sh` (`XDG_CONFIG_HOME`
counts, `CAGE_DIR` names another folder), a shell file that runs outside the cage. A harness without one is refused.

    program=/opt/tool/bin/tool        # default: the harness as found on PATH
    see=("$HOME/.local/share/tool")   # shown read-only
    write=("$HOME/.tool/login.json")  # shown writable; name a file, not a tree
    dev=(/dev/dri/renderD128)         # devices it may use: here the graphics card, for computing only
    pass=(TOOL_KEY)                   # variables handed in
    TOOL_KEY=$(pass show tool)
    lan=1                             # only when it must reach a private network
    reach=(models.example.internal)   # better: these hosts of a private network, and nothing else of it
    only=1                            # with reach: those hosts and nothing else, no internet, no name service

`DIR` must be an existing absolute path made for this one job. The cage refuses one that holds, or holds a link to, anything it
relies on (its settings, its programs, a shown path).

What it does not hold:

- The internet is open: what the model can read, it can also send away. With `only=1` it is closed, and what is read
  goes to the hosts of `reach` or nowhere.
- What is handed in with `pass`, `see` or `write` is in the model's hands: give it the one key it needs.
- Where a container forbids a fresh `/proc`, the harness sees the names, arguments, state and mounts of
  other processes and the open connections of the machine. It cannot stop them or read their variables or files.
- An address this machine gets while the harness runs is not closed when it is a public one (or with `lan=1`).

Offline test: `bash cage/test-cage.sh`.
