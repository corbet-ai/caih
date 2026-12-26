#!/usr/bin/env bash
# Offline test of `clcd meter` and `clcd start` with a made-up ssh and a made-up claude.
set -u
here=$(cd "$(dirname "$0")" && pwd)
t=$(mktemp -d "${TMPDIR:-/tmp}/clcd-remote-test.XXXXXX")
trap 'rm -rf "$t"' EXIT
mkdir -p "$t/bin" "$t/home" "$t/work dir"
# ssh: drop the options and the destination, run the script from stdin here
cat > "$t/bin/ssh" <<'STUB'
#!/usr/bin/env bash
while [ "$1" != -- ]; do shift; done
shift 2; exec "$@"
STUB
# claude: the meter call answers with FAKE_INFO; a work call shows directory, arguments and brief
cat > "$t/bin/claude" <<'STUB'
#!/usr/bin/env bash
if [[ " $* " == *" stream-json "* ]]; then
  echo '{"type":"system","subtype":"init"}'
  [ -n "$FAKE_INFO" ] || echo '{"type":"result","is_error":true,"result":"Not logged in"}'
  if [ -n "$FAKE_INFO" ]; then printf '{"type":"rate_limit_event","rate_limit_info":%s}\n' "$FAKE_INFO"; fi
  exit 0
fi
echo started >> "$HOME/started"
printf 'cwd=%s args=' "$PWD"; printf '[%s]' "$@"; echo; cat
STUB
chmod +x "$t/bin/ssh" "$t/bin/claude"
{ echo "#!/usr/bin/env bash"; echo "echo second-login >&2; exec claude \"\$@\""; } > "$t/bin/claude+two"; chmod +x "$t/bin/claude+two"
fails=0
check() { if [ "$2" = "$3" ]; then echo "PASS $1"; else echo "FAIL $1: got <$2>, want <$3>"; fails=1; fi; }
run() { env -u XDG_CONFIG_HOME -u CLCD_SETTINGS -u CLCD_CLAUDE PATH="$t/bin:$PATH" HOME="$t/home" CLCD_SSH="$t/bin/ssh" FAKE_INFO="$info" TZ=UTC "$here/clcd" "$@"; }
windows() { info='{"status":"allowed","rateLimitType":"seven_day","resetsAt":1800000000,"unifiedWindows":{"five_hour":{"utilization":'$1',"resetsAt":1700000000,"status":"allowed"},"seven_day":{"utilization":0.16,"resetsAt":1800000000,"status":"allowed"}}}'; }
printf -- '- do the "thing" $(not expanded) `nor this`\nsecond line\n' > "$t/brief"

windows 0.42
check fullest-window "$(run meter host)" "window=five_hour utilization=0.42 resets_at=1700000000 (2023-11-14 22:13 UTC)"
info='{"status":"allowed","rateLimitType":"five_hour","resetsAt":1700000000,"utilization":0.3}'
check older-report "$(run meter host)" "window=five_hour utilization=0.3 resets_at=1700000000 (2023-11-14 22:13 UTC)"
info='{"status":"rejected","rateLimitType":"five_hour","resetsAt":1700000000}'
check rejected-is-full "$(run meter host)" "window=five_hour utilization=1.0 resets_at=1700000000 (2023-11-14 22:13 UTC)"
info='{"status":"rejected","rateLimitType":"five_hour","resetsAt":1700000000,"unifiedWindows":{"five_hour":{"utilization":0.4,"resetsAt":1700000000,"status":"allowed"}}}'
check rejected-beats-a-window "$(run meter host)" "window=five_hour utilization=1.0 resets_at=1700000000 (2023-11-14 22:13 UTC)"
info=''; run meter host >/dev/null 2>&1; check no-figure "$?" 1
check says-why "$(run meter host 2>&1 | grep -c "Not logged in")" 1
run start host "$t/brief" >/dev/null 2>&1; check no-figure-starts-nothing "$?:$(cat "$t/home/started" 2>/dev/null)" 1:

windows 0.5
check brief-untouched "$(run start --model haiku --cwd "$t/work dir" host "$t/brief" -- --permission-mode plan 2>/dev/null)" \
  "cwd=$t/work dir args=[-p][--model][haiku][--permission-mode][plan]
$(cat "$t/brief")"
check default-home "$(run start host "$t/brief" 2>/dev/null | head -1)" "cwd=$t/home args=[-p][--model][sonnet]"
check chosen-login "$(run start --claude "env A=b claude+two" host "$t/brief" 2>&1 >/dev/null | grep -c second-login)" 2
check chosen-login-meter "$(run meter --claude claude+two host 2>&1 >/dev/null)" second-login
mkdir -p "$t/home/.config/caih"; echo ': "${CLCD_CLAUDE:=claude+two}"' > "$t/home/.config/caih/clcd.sh"
check login-from-settings "$(env -u XDG_CONFIG_HOME -u CLCD_SETTINGS -u CLCD_CLAUDE PATH="$t/bin:$PATH" HOME="$t/home" CLCD_SSH="$t/bin/ssh" FAKE_INFO="$info" "$here/clcd" meter host 2>&1 >/dev/null)" second-login
rm -rf "$t/home/.config"
rm -f "$t/home/started"
windows 0.95
run start host "$t/brief" >/dev/null 2>&1; check refuses-above "$?:$(cat "$t/home/started" 2>/dev/null)" 4:
run start --small host "$t/brief" >/dev/null 2>&1; check small-starts "$?:$(cat "$t/home/started")" 0:started
rm -f "$t/home/started"
windows 1.0
run start --small host "$t/brief" >/dev/null 2>&1; check never-at-the-limit "$?:$(cat "$t/home/started" 2>/dev/null)" 4:
windows 0.1
run start host "$t/missing" >/dev/null 2>&1; check missing-brief "$?" 2
run start --max-util most host "$t/brief" >/dev/null 2>&1; check bad-max "$?" 2
run meter -oProxyCommand=x >/dev/null 2>&1; check option-as-destination "$?" 2
run >/dev/null 2>&1; check usage "$?" 2
exit $fails
