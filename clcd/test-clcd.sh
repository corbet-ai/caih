#!/usr/bin/env bash
# Offline test: secrets reach curl on stdin, never in its arguments; what is left of the plan is printed.
set -u
here=$(cd "$(dirname "$0")" && pwd)
root=$(mktemp -d "${TMPDIR:-/tmp}/clcd-test.XXXXXX")
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/bin" "$root/home"
cat > "$root/bin/curl" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$STUB/args"
url=${!#}
for a in "$@"; do case $a in -K) cat >> "$STUB/config" ;; @-) cat >/dev/null ;; esac; done
case $url in
  */api/auth/login) echo '{"token":"tok-\"q\\x"}' ;;
  */api/settings/api-key) echo '{"apiKey":"key-made-up"}' ;;
  */ok/usage) echo '{"usage":{"rolling":{"status":"ok","percent":25,"resetsAt":"2030-01-01T00:00:00.000Z"},"weekly":{"status":"limited","percent":60,"resetsAt":null}}}' ;;
  */v1/models) echo '{"data":[{"id":"m-one"}]}' ;;
esac
STUB
chmod +x "$root/bin/curl"
out=$(env -i PATH="$root/bin:$PATH" HOME="$root/home" STUB="$root" FLA_BASE_URL=http://pool.invalid \
  CLAUDE_FLA_EMAIL=a@example.invalid CLAUDE_FLA_PASSWORD=pw-made-up "$here/claude-fla" models)
rc=$?
fails=0
check() { if "${@:2}"; then echo "PASS $1"; else echo "FAIL $1"; fails=1; fi; }
check exit-and-models test "$rc:$out" = "0:m-one"
# shellcheck disable=SC2016
check no-secret-in-arguments bash -c '! grep -qE "tok-|key-made-up|pw-made-up" "$1"' _ "$root/args"
check token-header-on-stdin grep -qF 'header = "authorization: Bearer tok-\"q\\x"' "$root/config"
check key-header-on-stdin grep -qF 'header = "authorization: Bearer key-made-up"' "$root/config"
go() { env -i PATH="$root/bin:$PATH" HOME="$root/home" STUB="$root" CLAUDE_GO_KEY=go-made-up CLAUDE_GO_USAGE_URL="$1" "$here/claude-go" usage 2>/dev/null; }
check usage-is-what-is-left test "$(go http://x.invalid/ok/usage)" = "$(printf 'OpenCode Go\t5 hour\t75%%\t2030-01-01T00:00:00.000Z\nOpenCode Go\tweekly\t0%%\t')"
check usage-without-a-reply test "$(go http://x.invalid/nothing; echo $?)" = 1
check usage-keeps-the-key bash -c '! grep -q go-made-up "$1" && grep -q go-made-up "$2"' _ "$root/args" "$root/config"

# Fake claude stub for launch tests.
printf '#!/usr/bin/env bash\nexit 0\n' > "$root/bin/claude"
chmod +x "$root/bin/claude"

# Name traversal via --name and CLAUDE_GO_NAME must not touch $HOME/.claude/settings.json.
mkdir -p "$root/home/.claude"
printf '{"untouched":true}' > "$root/home/.claude/settings.json"
env -i PATH="$root/bin:$PATH" HOME="$root/home" CLAUDE_GO_KEY=go-made-up \
  "$here/claude-go" --name ../../../.claude -- -p hi >/dev/null 2>&1
rc_flag=$?
check name-traversal-flag bash -c '[ "$1" = 2 ] && [ "$(cat "$2")" = '\''{"untouched":true}'\'' ]' _ "$rc_flag" "$root/home/.claude/settings.json"
env -i PATH="$root/bin:$PATH" HOME="$root/home" CLAUDE_GO_KEY=go-made-up \
  CLAUDE_GO_NAME=../../../.claude "$here/claude-go" -- -p hi >/dev/null 2>&1
rc_env=$?
check name-traversal-env bash -c '[ "$1" = 2 ] && [ "$(cat "$2")" = '\''{"untouched":true}'\'' ]' _ "$rc_env" "$root/home/.claude/settings.json"

# Concurrent launches sharing the default worker name must not collide on settings.json.new.
mkdir -p "$root/race-bin" "$root/race-seen" "$root/race-home"
REAL_JQ=$(command -v jq)
cat > "$root/race-bin/jq" <<'STUB'
#!/usr/bin/env bash
: > "$RACE_SEEN/$$"
for _ in $(seq 1 100); do
  count=$(find "$RACE_SEEN" -mindepth 1 -maxdepth 1 | wc -l)
  [ "$count" -ge 2 ] && break
  sleep 0.02
done
exec "$REAL_JQ" "$@"
STUB
chmod +x "$root/race-bin/jq"
env -i PATH="$root/race-bin:$root/bin:$PATH" HOME="$root/race-home" CLAUDE_GO_KEY=go-made-up \
  RACE_SEEN="$root/race-seen" REAL_JQ="$REAL_JQ" "$here/claude-go" -- -p hi >/dev/null 2>&1 &
pid1=$!
env -i PATH="$root/race-bin:$root/bin:$PATH" HOME="$root/race-home" CLAUDE_GO_KEY=go-made-up \
  RACE_SEEN="$root/race-seen" REAL_JQ="$REAL_JQ" "$here/claude-go" -- -p hi >/dev/null 2>&1 &
pid2=$!
wait "$pid1"; rc1=$?
wait "$pid2"; rc2=$?
race_dir="$root/race-home/.local/state/claude-go/default"
race_st="$race_dir/settings.json"
leftovers=$(find "$race_dir" -name 'settings.json.*' 2>/dev/null | wc -l)
check concurrent-settings-update bash -c '
  [ "$1" = 0 ] && [ "$2" = 0 ] && [ "$3" = 0 ] && jq -e ".includeCoAuthoredBy == false" "$4" >/dev/null 2>&1
' _ "$rc1" "$rc2" "$leftovers" "$race_st"
exit $fails
