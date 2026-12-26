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
  printf '[{"id":"ses_1","title":"opencode-t","directory":"%s","updated":%s}]\n' "$PWD" "$(command date +%s%3N)"
  exit 0
fi
printf '%s\n' "$@" > "$STUB/run-args"
echo x >> "$STUB/runs"
if [ "$(wc -l < "$STUB/runs")" = 1 ]; then
  [ -n "${STUB_FIRST:-}" ] && echo "$STUB_FIRST"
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
case $1 in 60|120) exit 0 ;; esac
exec "$REAL_SLEEP" "$@"
STUB
# With STUB_CLOCK every "date +%s" is four hours after the one before.
cat > "$root/bin/date" <<'STUB'
#!/usr/bin/env bash
if [ "$*" = +%s ] && [ -n "${STUB_CLOCK:-}" ]; then
  echo x >> "$STUB/clock"; echo $(( $(wc -l < "$STUB/clock") * 14400 ))
else exec "$REAL_DATE" "$@"; fi
STUB
chmod +x "$root/bin/"*
REAL_TIMEOUT=$(command -v timeout); REAL_SLEEP=$(command -v sleep); REAL_DATE=$(command -v date)

fails=0
check() { if "${@:2}"; then echo "PASS $1"; else echo "FAIL $1"; fails=1; fi; }
go() { # go <brief> [VAR=value...]: one call from $root, the brief as given
  local brief=$1; shift
  rm -f "$root/runs" "$root/run-args" "$root/timeout-args" "$root/clock"; rm -rf "$root/log"
  ( cd "$root" && env PATH="$root/bin:$PATH" HOME="$root/home" XDG_RUNTIME_DIR="$root" COCD_SETTINGS=/dev/null \
      OPENCODE_RUN_LOG_DIR="$root/log" STUB="$root" REAL_TIMEOUT="$REAL_TIMEOUT" REAL_SLEEP="$REAL_SLEEP" REAL_DATE="$REAL_DATE" \
      MUSE_START_POLL=1 MUSE_START_WATCHDOG=2 "$@" "$here/opencode-run" t work "$brief" 2 >"$root/out" 2>&1 )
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
exit $fails
