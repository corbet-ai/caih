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
exit $fails
