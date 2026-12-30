#!/usr/bin/env bash
# remote.sh: `clcd meter` and `clcd start`: a headless Claude Code worker on another machine, started only
# while the plan of that machine's login has room.
#
#   clcd meter [--claude CMD] <ssh-destination>
#       One tiny call there (haiku, no tools). Prints the fullest window of the plan:
#       `window=<name> utilization=<0..1> resets_at=<epoch> (<local time>)`.
#   clcd start [--claude CMD] [--model M] [--cwd DIR] [--max-util U] [--small] <ssh-destination> <brief-file> [-- <claude args>]
#       Reads the meter first. Above U (default 0.9) it starts nothing and exits 4 with the reset time; --small
#       starts all the same (a small package that commits as it goes). At the limit it never starts.
#       Then it runs `claude -p --model M` in DIR there (default sonnet, the home directory) and prints the answer.
#
# CMD is the shell command that starts Claude Code there (default CLCD_CLAUDE, else claude), for a machine with
# several logins: "env CLAUDE_CONFIG_DIR=<dir> claude". The remote login shell may be anything: every remote command is a bash script on the standard input of `bash -s`,
# and the brief travels inside it as base64, so it stands in no argument list. CLCD_SSH replaces `ssh`.
set -euo pipefail
CLCD_SSH=${CLCD_SSH:-ssh}
usage='usage: clcd meter [--claude CMD] <ssh-destination>
       clcd start [--claude CMD] [--model M] [--cwd DIR] [--max-util U] [--small] <ssh-destination> <brief-file> [-- <claude args>]
to run Claude Code against another model endpoint, call claude-go, claude-free, claude-fla or claude-local'

die() { echo "clcd: $1" >&2; exit "${2:-2}"; }
remote() { "$CLCD_SSH" -o BatchMode=yes -o ConnectTimeout=15 -- "$1" bash -s; }

# fullest_window <stream-json on stdin>: "name utilization resets_at" of the window with the least room.
# Newer versions of Claude Code report every window under unifiedWindows, older ones a single figure.
fullest_window() {
  python3 -I -c '
import json, sys
seen, said = [], "no answer"
for line in sys.stdin:
    try:
        message = json.loads(line)
        info = message.get("rate_limit_info")
    except (ValueError, AttributeError):
        continue
    if message.get("type") == "result":
        said = str(message.get("result"))[:200]
    if not isinstance(info, dict):
        continue
    windows = list((info.get("unifiedWindows") or {}).items())
    windows.append((info.get("rateLimitType") or "unknown", info))
    for name, w in windows:
        used = 1.0 if w.get("status") == "rejected" else w.get("utilization")
        if used is not None:
            seen.append((float(used), int(w.get("resetsAt") or 0), name))
if not seen:
    sys.exit("clcd: the answer names no limit; Claude Code said: " + said)
used, reset, name = max(seen)
print(name, used, reset)
'
}

meter() {
  remote "$1" <<SCRIPT | fullest_window
cd /tmp && $claude -p "Reply with the single word ok." --model haiku --output-format stream-json --verbose \\
  --strict-mcp-config --tools "" --setting-sources "" --no-session-persistence </dev/null
SCRIPT
}

show() {
  local when=unknown
  if [ "$3" -gt 0 ]; then when=$(python3 -I -c 'import sys, time; print(time.strftime("%Y-%m-%d %H:%M %Z", time.localtime(int(sys.argv[1]))))' "$3"); fi
  echo "window=$1 utilization=$2 resets_at=$3 ($when)"
}

destination() { case $1 in ''|-*) die "not an ssh destination: $1" ;; esac; }

claude=${CLCD_CLAUDE:-claude}
cmd=${1:-}; shift || true
case $cmd in
  meter)
    if [ "${1:-}" = --claude ]; then claude=${2:?--claude needs a value}; shift 2; fi
    [ $# -eq 1 ] || die "$usage"
    destination "$1"
    read -r window util reset < <(meter "$1") || die "could not read the meter on $1" 1
    show "$window" "$util" "$reset" ;;
  start)
    model=sonnet; cwd=''; max=0.9; small=0
    while [ $# -gt 0 ]; do
      case $1 in
        --claude) claude=${2:?--claude needs a value}; shift 2 ;;
        --model) model=${2:?--model needs a value}; shift 2 ;;
        --cwd) cwd=${2:?--cwd needs a value}; shift 2 ;;
        --max-util) max=${2:?--max-util needs a value}; shift 2 ;;
        --small) small=1; shift ;;
        -*) die "unknown option $1" ;;
        *) break ;;
      esac
    done
    [ $# -ge 2 ] || die "$usage"
    dest=$1; brief=$2; shift 2
    if [ "${1:-}" = -- ]; then shift; fi
    destination "$dest"
    [ -f "$brief" ] && [ -r "$brief" ] && [ -s "$brief" ] || die "$brief is empty, missing or not readable"
    [[ $max =~ ^(0(\.[0-9]+)?|1(\.0+)?)$ ]] || die "--max-util: a number from 0 to 1, not $max"
    read -r window util reset < <(meter "$dest") || die "could not read the meter on $dest" 1
    state=$(python3 -I -c 'import sys
used, most, small = float(sys.argv[1]), float(sys.argv[2]), sys.argv[3] == "1"
print("full" if used >= 1 else "over" if used > most and not small else "go")' "$util" "$max" "$small")
    seen=$(show "$window" "$util" "$reset")
    case $state in
      go) echo "clcd: $dest $seen; starting (model $model)" >&2 ;;
      full) echo "clcd: $dest is at its limit: $seen; start it at the reset" >&2; exit 4 ;;
      *) echo "clcd: $dest is above $max: $seen; only --small packages now" >&2; exit 4 ;;
    esac
    b64=$(base64 < "$brief" | tr -d '\n')
    args=$(printf ' %q' --model "$model" "$@")
    # shellcheck disable=SC2016
    {
      printf 'set -euo pipefail\ncd -- %s\n' "$(if [ -n "$cwd" ]; then printf '%q' "$cwd"; else echo '"$HOME"'; fi)"
      printf 'printf %%s %s | base64 -d | %s -p%s\n' "$b64" "$claude" "$args"
    } | remote "$dest" ;;
  *) die "$usage" ;;
esac
