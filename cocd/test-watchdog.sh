#!/usr/bin/env bash
# Offline tests for the opencode-run startup watchdog.
# Uses a stub `opencode` (no network, no real model), temp HOME/XDG_RUNTIME_DIR.
set -u
here=$(cd "$(dirname "$0")" && pwd)
root=$(mktemp -d "${TMPDIR:-/tmp}/muse-wd-test.XXXXXX")
trap 'rm -rf "$root"' EXIT
fails=0
# The program runs beside a stand-in claude-go that always allows.
mkdir -p "$root/prog"
cp "$here/opencode-run" "$root/prog/"
printf '#!/usr/bin/env bash\nexit 0\n' > "$root/prog/claude-go"
chmod +x "$root/prog/"*

note() { printf '%s\n' "$*"; }
result() { # result <name> <ok|fail> <detail>
  if [ "$2" = ok ]; then note "PASS $1: $3"; else note "FAIL $1: $3"; fails=$((fails + 1)); fi
}

# ---------------------------------------------------------------- stub A: hang
a=$root/hang
mkdir -p "$a/bin" "$a/home" "$a/xdg" "$a/work"
printf 'test brief\n' > "$a/brief.txt"
: > "$a/pids"
cat > "$a/bin/opencode" <<'STUB'
#!/usr/bin/env bash
case "$1" in
  session) printf '[]\n' ;;
  run)
    sleep 300 &
    child=$!
    printf '%s %s\n' "$$" "$child" >> "$STUB_PIDS"
    wait "$child"
    ;;
esac
exit 0
STUB
chmod +x "$a/bin/opencode"

t0=$(date +%s)
env -u XDG_STATE_HOME -u XDG_CONFIG_HOME -u OPENCODE_RUN_LOG_DIR -u COCD_SETTINGS PATH="$a/bin:$PATH" HOME="$a/home" XDG_RUNTIME_DIR="$a/xdg" STUB_PIDS="$a/pids" \
  MUSE_START_WATCHDOG=3 MUSE_START_POLL=1 \
  "$root/prog/opencode-run" t "$a/work" "$a/brief.txt" 3 2>"$a/stderr.txt"
rc=$?
elapsed=$(( $(date +%s) - t0 ))
log="$a/home/.local/state/opencode-run/opencode-t.log"

note "--- stub A (hang): rc=$rc elapsed=${elapsed}s"
note "--- stub A log ($log):"
cat "$log" 2>/dev/null || note "(no log)"
note "--- stub A stderr:"
cat "$a/stderr.txt"

[ "$rc" -eq 3 ] && result A-exit ok "exit 3" || result A-exit fail "rc=$rc, want 3"
[ "$elapsed" -le 15 ] && result A-time ok "finished in ${elapsed}s (<=15s)" || result A-time fail "${elapsed}s > 15s"
grep -qF '=== retrying once under title t-r1' "$log" 2>/dev/null &&
  result A-retry ok "logged retry under title t-r1" || result A-retry fail "missing retry log line"
grep -qE '=== startup hang: no session within 3s; killing process group [0-9]+ ' "$log" 2>/dev/null &&
  result A-kill ok "logged process-group kill" || result A-kill fail "missing hang/kill log line"
grep -qF 'opencode-run: startup hang twice (title t-r1); opencode never created a session' "$a/stderr.txt" &&
  result A-stderr ok "second-hang message on stderr" || result A-stderr fail "missing stderr message"
grep -qF 'opencode-run: startup hang twice (title t-r1); opencode never created a session' "$log" 2>/dev/null &&
  result A-log2 ok "second-hang message in log" || result A-log2 fail "missing log message"

leftover=""
while read -r p; do
  [ -n "$p" ] || continue
  if ps -o pid= -p "$p" >/dev/null 2>&1; then leftover="$leftover $p"; fi
done < "$a/pids"
[ -z "$leftover" ] && result A-clean ok "no stub processes left (pids: $(tr '\n' ' ' < "$a/pids"))" ||
  result A-clean fail "still running:$leftover"

# -------------------------------------------------------------- stub B: normal
b=$root/ok
mkdir -p "$b/bin" "$b/home" "$b/xdg" "$b/work"
printf 'test brief\n' > "$b/brief.txt"
cat > "$b/bin/opencode" <<'STUB'
#!/usr/bin/env bash
case "$1" in
  session)
    printf '[{"id":"ses_test0001","title":"opencode-%s","directory":"%s","updated":%s}]\n' \
      "$STUB_TITLE" "$PWD" "$(date +%s%3N)"
    ;;
  run) sleep 4 ;;
esac
exit 0
STUB
chmod +x "$b/bin/opencode"

t0=$(date +%s)
env -u XDG_STATE_HOME -u XDG_CONFIG_HOME -u OPENCODE_RUN_LOG_DIR -u COCD_SETTINGS PATH="$b/bin:$PATH" HOME="$b/home" XDG_RUNTIME_DIR="$b/xdg" STUB_TITLE=t \
  MUSE_START_WATCHDOG=2 MUSE_START_POLL=1 \
  "$root/prog/opencode-run" t "$b/work" "$b/brief.txt" 3 2>"$b/stderr.txt"
rc=$?
elapsed=$(( $(date +%s) - t0 ))
log="$b/home/.local/state/opencode-run/opencode-t.log"

note "--- stub B (normal): rc=$rc elapsed=${elapsed}s"
note "--- stub B log ($log):"
cat "$log" 2>/dev/null || note "(no log)"
note "--- stub B stderr:"
cat "$b/stderr.txt"

[ "$rc" -eq 0 ] && result B-exit ok "exit 0" || result B-exit fail "rc=$rc, want 0"
grep -qF '=== done' "$log" 2>/dev/null &&
  result B-done ok "logged '=== done'" || result B-done fail "missing '=== done'"
grep -qF '=== startup hang' "$log" 2>/dev/null &&
  result B-nohang fail "watchdog fired on a healthy run" || result B-nohang ok "watchdog did not fire"

# ---------------------------------------------------- stub C: legacy title only
# A lane started before the rename still has a "muse-<title>" session. A fresh
# `updated` on that legacy title must count as alive, exactly like the new one.
c=$root/legacy
mkdir -p "$c/bin" "$c/home" "$c/xdg" "$c/work"
printf 'test brief\n' > "$c/brief.txt"
cat > "$c/bin/opencode" <<'STUB'
#!/usr/bin/env bash
case "$1" in
  session)
    printf '[{"id":"ses_test0003","title":"muse-%s","directory":"%s","updated":%s}]\n' \
      "$STUB_TITLE" "$PWD" "$(date +%s%3N)"
    ;;
  run)
    printf '%s\n' "$*" > "$STUB_ARGS"
    sleep 4
    ;;
esac
exit 0
STUB
chmod +x "$c/bin/opencode"

t0=$(date +%s)
env -u XDG_STATE_HOME -u XDG_CONFIG_HOME -u OPENCODE_RUN_LOG_DIR -u COCD_SETTINGS PATH="$c/bin:$PATH" HOME="$c/home" XDG_RUNTIME_DIR="$c/xdg" STUB_TITLE=t STUB_ARGS="$c/args" \
  MUSE_START_WATCHDOG=2 MUSE_START_POLL=1 \
  "$root/prog/opencode-run" t "$c/work" "$c/brief.txt" 3 2>"$c/stderr.txt"
rc=$?
elapsed=$(( $(date +%s) - t0 ))
log="$c/home/.local/state/opencode-run/opencode-t.log"

note "--- stub C (legacy title): rc=$rc elapsed=${elapsed}s"
note "--- stub C log ($log):"
cat "$log" 2>/dev/null || note "(no log)"
note "--- stub C stderr:"
cat "$c/stderr.txt"

[ "$rc" -eq 0 ] && result C-exit ok "exit 0" || result C-exit fail "rc=$rc, want 0"
grep -qF '=== startup hang' "$log" 2>/dev/null &&
  result C-nohang fail "watchdog fired on a legacy-titled session" || result C-nohang ok "legacy 'muse-' title counted as alive"
grep -qF -- '--session ses_test0003' "$c/args" 2>/dev/null &&
  result C-session ok "passed --session ses_test0003" || result C-session fail "missing --session ses_test0003 ($(cat "$c/args" 2>/dev/null))"

# ---------------------------------------------------------------- syntax check
if bash -n "$here/opencode-run"; then result syntax ok "bash -n ./opencode-run"; else result syntax fail "bash -n ./opencode-run"; fi

note "=== $(( 14 - fails ))/14 checks passed"
exit $(( fails > 0 ))
