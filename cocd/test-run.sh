#!/usr/bin/env bash
# Offline tests of opencode-run: time limit, brief, the text after --, and failure lines of one attempt.
set -u
here=$(cd "$(dirname "$0")" && pwd)
root=$(mktemp -d "${TMPDIR:-/tmp}/cocd-test.XXXXXX")
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/bin" "$root/home" "$root/work"
printf -- '- a brief that starts with a dash\n' > "$root/brief.txt"
printf '  \n' > "$root/empty.txt"
cat > "$root/bin/opencode" <<'STUB'
#!/usr/bin/env bash
if [ "$1" = session ]; then
  [ -n "${STUB_LIST_HANGS:-}" ] && exec sleep 30
  if [ -n "${STUB_LIST_FAIL_ONCE:-}" ] && [ ! -f "$STUB/list-failed" ]; then
    : > "$STUB/list-failed"
    exit 1
  fi
  printf '[{"id":"ses_1","title":"opencode-t","directory":"%s","updated":%s}]\n' "$PWD" "$(command date +%s%3N)"
  exit 0
fi
printf '%s\n' "$@" > "$STUB/run-args"
echo x >> "$STUB/runs"
run_no=$(wc -l < "$STUB/runs")
if [ -n "${STUB_HOLD_ON_RUN:-}" ] && [ "$run_no" = "$STUB_HOLD_ON_RUN" ]; then
  echo "$$" > "$STUB/held-pid"
  : > "$STUB/held-ready"
  exec sleep 30
fi
if [ "$run_no" = 1 ]; then
  [ -n "${STUB_FIRST:-}" ] && echo "$STUB_FIRST"
  exit "${STUB_RC:-0}"
fi
if [ -n "${STUB_HOLD_ON_RUN:-}" ]; then
  exit "${STUB_RC:-0}"
fi
echo fine
STUB
cat > "$root/bin/timeout" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$1 $2 $3 $4" >> "$STUB/timeout-args"
exec "$REAL_TIMEOUT" "$@"
STUB
cat > "$root/bin/sleep" <<'STUB'
#!/usr/bin/env bash
case $1 in 60|120|180) exit 0 ;; esac
exec "$REAL_SLEEP" "$@"
STUB
# With STUB_CLOCK every "date +%s" is four hours after the one before.
cat > "$root/bin/date" <<'STUB'
#!/usr/bin/env bash
if [ "$*" = +%s ] && [ -n "${STUB_CLOCK:-}" ]; then
  echo x >> "$STUB/clock"; echo $(( $(wc -l < "$STUB/clock") * 14400 ))
else exec "$REAL_DATE" "$@"; fi
STUB
# The program runs from a folder of its own, with a stand-in claude-go beside it: it refuses when the file "empty" is
# there, and from the second question on with STUB_EMPTY_LATER. No claude-go on PATH is asked.
mkdir -p "$root/prog"
cp "$here/opencode-run" "$root/prog/"
cat > "$root/prog/claude-go" <<'STUB'
#!/usr/bin/env bash
echo "$*" >> "$STUB/checks"
if [ -f "$STUB/empty" ] || { [ -n "${STUB_EMPTY_LATER:-}" ] && [ "$(wc -l < "$STUB/checks")" -gt 1 ]; }; then
  echo "claude-go: usage limit reached: made up" >&2
  exit 1
fi
STUB
chmod +x "$root/bin/"* "$root/prog/"*
REAL_TIMEOUT=$(command -v timeout); REAL_SLEEP=$(command -v sleep); REAL_DATE=$(command -v date)

fails=0
check() { if "${@:2}"; then echo "PASS $1"; else echo "FAIL $1"; fails=1; fi; }
go() { # go <brief> [VAR=value...]: one call from $root, the brief as given
  local brief=$1; shift
  rm -f "$root/runs" "$root/run-args" "$root/timeout-args" "$root/clock" "$root/checks"; rm -rf "$root/log"
  ( cd "$root" && env PATH="$root/bin:$PATH" HOME="$root/home" XDG_RUNTIME_DIR="$root" COCD_SETTINGS=/dev/null \
      OPENCODE_RUN_LOG_DIR="$root/log" STUB="$root" REAL_TIMEOUT="$REAL_TIMEOUT" REAL_SLEEP="$REAL_SLEEP" REAL_DATE="$REAL_DATE" \
      MUSE_START_POLL=1 MUSE_START_WATCHDOG=2 "$@" "$root/prog/opencode-run" t work "$brief" 2 >"$root/out" 2>&1 )
  rc=$?
  runs=$(wc -l 2>/dev/null < "$root/runs" || echo 0)
}

go brief.txt
check relative-brief test "$rc:$runs" = 0:1
# shellcheck disable=SC2016
check text-after-dashes bash -c '[ "$(tail -n 2 "$1")" = "$(printf -- "--\n- a brief that starts with a dash")" ]' _ "$root/run-args"
check kill-after grep -qx -- '-k 30 3h opencode' "$root/timeout-args"
go brief.txt STUB_RC=124
check limit-ends-the-loop test "$rc:$runs" = 124:1
go brief.txt STUB_RC=137 STUB_CLOCK=1
check killed-after-limit-ends test "$rc:$runs" = 124:1
go brief.txt STUB_RC=137
check killed-early-is-retried test "$rc:$runs" = 0:2
go brief.txt STUB_FIRST='error 429 rate limit'
check old-failure-lines-ignored test "$rc:$runs" = 0:2
go empty.txt
check empty-brief test "$rc:$runs" = 2:0
go missing.txt
check missing-brief test "$rc:$runs" = 2:0
started=$(command date +%s)
go brief.txt STUB_LIST_HANGS=1
check hung-list-is-bounded test $(( $(command date +%s) - started )) -lt 20

# Row 8: fd 9 holding the Qwen lock must not be inherited by the background opencode child.
run_qwen_kill() {
  local sig=$1
  rm -f "$root/runs" "$root/run-args" "$root/timeout-args" "$root/clock" "$root/held-pid" "$root/held-ready" "$root/opencode-run-qwen.lock"
  rm -rf "$root/log"
  ( cd "$root" && exec env PATH="$root/bin:$PATH" HOME="$root/home" XDG_RUNTIME_DIR="$root" COCD_SETTINGS=/dev/null \
      OPENCODE_RUN_LOG_DIR="$root/log" STUB="$root" REAL_TIMEOUT="$REAL_TIMEOUT" REAL_SLEEP="$REAL_SLEEP" REAL_DATE="$REAL_DATE" \
      MUSE_START_POLL=1 MUSE_START_WATCHDOG=2 QWEN_FALLBACK=1 STUB_RC=1 STUB_HOLD_ON_RUN=4 \
      "$root/prog/opencode-run" t work brief.txt 5 >"$root/out" 2>&1 ) &
  runner_pid=$!
  for _ in $(seq 1 50); do
    [ -f "$root/held-ready" ] && break
    "$REAL_SLEEP" 0.1
  done
  held_pid=$(cat "$root/held-pid" 2>/dev/null || echo "")
  kill "-$sig" "$runner_pid" 2>/dev/null || true
  wait "$runner_pid" 2>/dev/null || true
  "$REAL_SLEEP" 0.2
}

run_qwen_kill KILL
lock_free_kill=0
[ -n "$held_pid" ] && flock -n "$root/opencode-run-qwen.lock" true && lock_free_kill=1
check qwen-lock-released-on-sigkill test "$lock_free_kill" = 1
[ -n "$held_pid" ] && kill -9 "$held_pid" 2>/dev/null || true

run_qwen_kill TERM
lock_free_term=0
child_gone=0
[ -n "$held_pid" ] && flock -n "$root/opencode-run-qwen.lock" true && lock_free_term=1
[ -n "$held_pid" ] && ! kill -0 "$held_pid" 2>/dev/null && child_gone=1
check qwen-term-stops-child test "$lock_free_term:$child_gone" = 1:1
[ -n "$held_pid" ] && kill -9 "$held_pid" 2>/dev/null || true

# Row 9b: a local session lookup failure must not trip the free-tier cooldown or switch to paid.
rm -f "$root/list-failed" "$root/opencode-run-free-cooldown"
go brief.txt MUSE_FREE_MODEL=free/model MUSE_MODEL=paid/model STUB_LIST_FAIL_ONCE=1
check session-lookup-failure-does-not-trip-free-cooldown bash -c '
  [ "$1" = 0 ] && [ ! -e "$2" ] && grep -qx "free/model" "$3"
' _ "$rc" "$root/opencode-run-free-cooldown" "$root/run-args"

# The plan guard.
go brief.txt
check plan-with-room-runs test "$rc:$runs:$(cat "$root/checks")" = 0:1:check
: > "$root/empty"
go brief.txt
check empty-plan-starts-nothing test "$rc:$runs" = 1:0
check refusal-is-logged grep -q 'refused (opencode-go/.*usage limit reached' "$root/log/opencode-t.log"
go brief.txt MUSE_MODEL=litellm/some
check other-provider-runs-with-an-empty-plan test "$rc:$runs" = 0:1
rm "$root/empty"
go brief.txt STUB_RC=1 STUB_EMPTY_LATER=1
check plan-emptied-stops-the-retry test "$rc:$runs" = 1:1
go brief.txt MUSE_MODEL=opencode/some
check paid-per-request-is-refused test "$rc:$runs" = 1:0
check paid-per-request-says-so grep -q 'opencode/ models are paid per request' "$root/out"
go brief.txt MUSE_MODEL=opencode/some-free
check a-free-model-runs test "$rc:$runs" = 0:1
mv "$root/prog/claude-go" "$root/claude-go.away"
go brief.txt PATH="$root/bin:/usr/bin:/bin"
if [ -z "$(PATH=/usr/bin:/bin command -v claude-go)" ]; then
  check no-claude-go-refuses test "$rc:$runs" = 1:0
fi
exit $fails
