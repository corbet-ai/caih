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
  http://away.invalid/*) exit 7 ;;
  */api/auth/login) echo '{"token":"tok-\"q\\x"}' ;;
  */api/settings/api-key) echo '{"apiKey":"key-made-up"}' ;;
  */usage) cat "$STUB/reply" 2>/dev/null ;;
  */v1/models) echo '{"data":[{"id":"m-one"}]}' ;;
esac
STUB
# No waiting between tries.
printf '#!/usr/bin/env bash\nexit 0\n' > "$root/bin/sleep"
chmod +x "$root/bin/curl" "$root/bin/sleep"
# reply USED5H USEDWEEK USEDMONTH [STATUS-OF-WEEK]: what the plan answers, in percent used.
reply() {
  printf '{"usage":{"rolling":{"status":"ok","percent":%s,"resetsAt":"2030-01-01T00:00:00.000Z"},"weekly":{"status":"%s","percent":%s,"resetsAt":null},"monthly":{"status":"ok","percent":%s,"resetsAt":null}}}\n' \
    "$1" "${4:-ok}" "$2" "$3" > "$root/reply"
}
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
# With the pool's own key at hand nobody logs in, and the admin's password is not even asked for.
rm -f "$root/args" "$root/config"
out=$(env -i PATH="$root/bin:$PATH" HOME="$root/home" STUB="$root" FLA_BASE_URL=http://pool.invalid \
  CLAUDE_FLA_KEY=fla-made-up "$here/claude-fla" models; echo "rc $?")
check ready-key-lists-the-models test "$out" = "m-one
rc 0"
check ready-key-needs-no-login bash -c '! grep -q "auth/login\|api-key" "$1"' _ "$root/args"
check ready-key-stays-off-the-arguments bash -c '! grep -q fla-made-up "$1" && grep -q fla-made-up "$2"' _ "$root/args" "$root/config"
# A key command that fails is an error: a login nobody asked for would be a surprise.
out=$(env -i PATH="$root/bin:$PATH" HOME="$root/home" STUB="$root" FLA_BASE_URL=http://pool.invalid \
  CLAUDE_FLA_KEY_COMMAND=false CLAUDE_FLA_EMAIL=a@example.invalid CLAUDE_FLA_PASSWORD=pw-made-up "$here/claude-fla" models 2>&1; echo "rc $?")
check failing-key-command-is-no-login bash -c 'case $1 in *"neither CLAUDE_FLA_KEY"*"rc 2") exit 0 ;; esac; exit 1' _ "$out"
# A pool that is away is a fault of the network, not of the model that was asked for.
out=$(env -i PATH="$root/bin:$PATH" HOME="$root/home" STUB="$root" FLA_BASE_URL=http://away.invalid \
  CLAUDE_FLA_KEY=fla-made-up "$here/claude-fla" -- -p hi 2>&1; echo "rc $?")
check absent-pool-is-a-network-fault test "$out" = "claude-fla: network error: http://away.invalid not reachable
rc 1"
go() { env -i PATH="$root/bin:$PATH" HOME="$root/home" STUB="$root" CLAUDE_GO_KEY=go-made-up CLAUDE_GO_USAGE_URL="$1" "$here/claude-go" usage 2>/dev/null; }
reply 25 60 10 rate-limited
check usage-is-what-is-left test "$(go http://x.invalid/ok/usage)" = "$(printf 'OpenCode Go\t5 hour\t75%%\t2030-01-01T00:00:00.000Z\nOpenCode Go\tweekly\t0%%\t\nOpenCode Go\tmonthly\t90%%\t')"
rm -rf "$root/home/.local"
check usage-without-a-reply test "$(go http://x.invalid/nothing; echo $?)" = 1
check usage-keeps-the-key bash -c '! grep -q go-made-up "$1" && grep -q go-made-up "$2"' _ "$root/args" "$root/config"

# Fake claude stub for launch tests: it notes that it was started and with what.
printf '#!/usr/bin/env bash\n[ -z "${STUB:-}" ] || { printf "%%s\\n" "$@" > "$STUB/claude-args"; env > "$STUB/claude-env"; }\nexit 0\n' > "$root/bin/claude"
chmod +x "$root/bin/claude"

reply 40 40 40
# Name traversal via --name and CLAUDE_GO_NAME must not touch $HOME/.claude/settings.json.
mkdir -p "$root/home/.claude"
printf '{"untouched":true}' > "$root/home/.claude/settings.json"
env -i PATH="$root/bin:$PATH" HOME="$root/home" CLAUDE_GO_KEY=go-made-up STUB="$root" \
  "$here/claude-go" --name ../../../.claude -- -p hi >/dev/null 2>&1
rc_flag=$?
check name-traversal-flag bash -c '[ "$1" = 2 ] && [ "$(cat "$2")" = '\''{"untouched":true}'\'' ]' _ "$rc_flag" "$root/home/.claude/settings.json"
env -i PATH="$root/bin:$PATH" HOME="$root/home" CLAUDE_GO_KEY=go-made-up STUB="$root" \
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
  STUB="$root" RACE_SEEN="$root/race-seen" REAL_JQ="$REAL_JQ" "$here/claude-go" -- -p hi >/dev/null 2>&1 &
pid1=$!
env -i PATH="$root/race-bin:$root/bin:$PATH" HOME="$root/race-home" CLAUDE_GO_KEY=go-made-up \
  STUB="$root" RACE_SEEN="$root/race-seen" REAL_JQ="$REAL_JQ" "$here/claude-go" -- -p hi >/dev/null 2>&1 &
pid2=$!
wait "$pid1"; rc1=$?
wait "$pid2"; rc2=$?
race_dir="$root/race-home/.local/state/claude-go/default"
race_st="$race_dir/settings.json"
leftovers=$(find "$race_dir" -name 'settings.json.*' 2>/dev/null | wc -l)
check concurrent-settings-update bash -c '
  [ "$1" = 0 ] && [ "$2" = 0 ] && [ "$3" = 0 ] && jq -e ".includeCoAuthoredBy == false" "$4" >/dev/null 2>&1
' _ "$rc1" "$rc2" "$leftovers" "$race_st"

# `ask`: no Claude Code and no folder of its own. The key goes to caig in a variable, never in an argument, and what the
# key came from does not go along.
cat > "$root/bin/caig" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$@" > "$STUB/caig-args"
env > "$STUB/caig-env"
cat > "$STUB/caig-in"
echo "an answer"
STUB
chmod +x "$root/bin/caig"
ask() { # ask NAME [VAR=value...] -- <arguments>: rc, $root/out, $root/err
  local me=$1 vars=(); shift
  while [ "$1" != -- ]; do vars+=("$1"); shift; done; shift
  rm -rf "$root"/caig-* "$root/claude-args" "$root/args" "$root/ask-home"
  mkdir "$root/ask-home"
  rc=0
  echo "a question" | env -i PATH="$root/bin:$PATH" HOME="$root/ask-home" STUB="$root" "${vars[@]}" "$here/$me" ask "$@" \
    >"$root/out" 2>"$root/err" || rc=$?
}
said() { tr '\n' ' ' < "$root/caig-args"; }
ask claude-fla FLA_BASE_URL=http://pool.invalid CLAUDE_FLA_KEY_COMMAND='echo fla-made-up' -- --model m-one --json --inputs inputs
check ask-answers test "$rc:$(cat "$root/out"):$(cat "$root/caig-in")" = "0:an answer:a question"
check ask-passes-on test "$(said)" = "ask --endpoint http://pool.invalid --key-env CLCD_ASK_KEY --model m-one --json --inputs inputs "
check ask-hands-in-the-key grep -qx 'CLCD_ASK_KEY=fla-made-up' "$root/caig-env"
check ask-keeps-the-sources bash -c '! grep -q "^CLAUDE_FLA_KEY" "$1"' _ "$root/caig-env"
check ask-starts-nothing-else bash -c '[ ! -e "$1" ] && [ ! -e "$2" ] && [ -z "$(ls -A "$3")" ]' _ "$root/claude-args" "$root/args" "$root/ask-home"
ask claude-free CLAUDE_FREE_MODELSCOPE_KEY=ms-made-up -- --provider modelscope --model m-two
check ask-free-provider test "$(said)" = "ask --endpoint https://api-inference.modelscope.ai --key-env CLCD_ASK_KEY --model m-two "
# A server of one's own: address and key come from the settings, and nobody guesses a model.
ask claude-local CLAUDE_LOCAL_URL=http://own.invalid CLAUDE_LOCAL_KEY_COMMAND='echo own-made-up' -- --model m-own --json
check ask-own-server test "$rc:$(said)" = "0:ask --endpoint http://own.invalid --key-env CLCD_ASK_KEY --model m-own --json "
check ask-own-server-key bash -c 'grep -qx CLCD_ASK_KEY=own-made-up "$1" && ! grep -q "^CLAUDE_LOCAL_KEY" "$1"' _ "$root/caig-env"
ask claude-local CLAUDE_LOCAL_URL=http://own.invalid CLAUDE_LOCAL_KEY=own-made-up --
check ask-own-server-needs-a-model bash -c '[ "$1" = 2 ] && [ ! -e "$2" ] && grep -q "which model" "$3"' _ "$rc" "$root/caig-args" "$root/err"
own() { # own URL <arguments>: what the stub of claude was started with, or why it was not
  rm -f "$root"/claude-* "$root/args"
  env -i PATH="$root/bin:$PATH" HOME="$root/home" STUB="$root" CLAUDE_LOCAL_URL="$1" CLAUDE_LOCAL_KEY=own-made-up "$here/claude-local" "${@:2}" 2>&1; echo "rc $?"
}
check own-server-lists-its-models test "$(own http://own.invalid models)" = "m-one
rc 0"
check own-server-runs-claude bash -c '[ "$1" = "rc 0" ] && grep -qx ANTHROPIC_BASE_URL=http://own.invalid "$2" && grep -qx ANTHROPIC_AUTH_TOKEN=own-made-up "$2" \
  && grep -qx ANTHROPIC_SMALL_FAST_MODEL=m-own "$2" && ! grep -q "^CLAUDE_LOCAL_KEY" "$2"' _ "$(own http://own.invalid --model m-own -- -p hi)" "$root/claude-env"
check own-server-key-stays-off-the-arguments bash -c '! grep -q own-made-up "$1"' _ "$root/args"
check own-server-away test "$(own http://away.invalid --model m-own -- -p hi)" = "claude-local: network error: http://away.invalid not reachable, or it refused the key
rc 1"
reply 40 40 40
ask claude-go CLAUDE_GO_KEY=go-made-up -- --json
check ask-go-names-a-conversation bash -c '[[ $1 =~ --header\ x-opencode-session:\ [0-9a-f-]{36}\ --json\ $ ]]' _ "$(said)"
reply 91 0 0
ask claude-go CLAUDE_GO_KEY=go-made-up --
check ask-go-keeps-the-reserve bash -c '[ "$1" = 1 ] && [ ! -e "$2" ] && grep -q "usage limit reached" "$3"' _ "$rc" "$root/caig-args" "$root/err"
reply 40 40 40

# The guard: nothing starts on a plan that is too low or cannot be read.
state=$root/home/.local/state/claude-go
last=$state/usage.last
run() { # run [VAR=value...] -- <claude-go arguments>: rc, $root/err, and whether claude was started
  local vars=()
  while [ "$1" != -- ]; do vars+=("$1"); shift; done; shift
  rm -f "$root/claude-args"
  env -i PATH="$root/bin:$PATH" HOME="$root/home" STUB="$root" CLAUDE_GO_KEY=go-made-up "${vars[@]}" \
    "$here/claude-go" "$@" >"$root/out" 2>"$root/err"
  rc=$?
  started=0; [ -f "$root/claude-args" ] && started=1
}
keep() { # keep AGE-SECONDS PERCENT-LEFT: a saved reading
  mkdir -p "$state"
  { echo $(($(date +%s) - $1)); for w in '5 hour' weekly monthly; do printf 'OpenCode Go\t%s\t%s%%\t\n' "$w" "$2"; done; } > "$last"
}
starts() { rm -f "$last"; run "${@:2}" -- -p hi; check "$1" test "$rc:$started" = 0:1; }
refused() { rm -f "$last"; run "${@:2}" -- -p hi; check "$1" test "$rc:$started" = 1:0; }
reply 40 40 40; starts plenty-starts
reply 90 97 97; starts at-the-reserves-starts
reply 100 0 0; refused empty-plan
reply 91 0 0; refused five-hour-under-10
check refusal-says-usage-limit grep -q 'usage limit reached: 5 hour 9% left' "$root/err"
reply 0 98 0; refused week-under-3
reply 0 0 98; refused month-under-3
reply 0 10 0 rate-limited; refused rate-limited-window
reply 91 0 0; starts reserve-can-be-lowered CLAUDE_GO_RESERVE_5H=5
printf ': "${CLAUDE_GO_RESERVE_5H:=5}"\n' > "$root/clcd.sh"; starts settings-file-sets-the-reserve CLCD_SETTINGS="$root/clcd.sh"
reply 40 40 40; refused reserve-can-be-raised CLAUDE_GO_RESERVE_WEEK=70
refused reserve-not-a-number CLAUDE_GO_RESERVE_WEEK=much
echo '{"usage":{"rolling":{"status":"ok","percent":1},"weekly":{"status":"ok","percent":1}}}' > "$root/reply"; refused monthly-missing
rm "$root/reply"; refused unreadable
check refusal-says-unknown grep -q 'usage limit unknown' "$root/err"
keep 120 60; run -- -p hi; check saved-recent-and-plenty-starts test "$rc:$started" = 0:1
keep 660 60; run -- -p hi; check saved-too-old test "$rc:$started" = 1:0
keep 120 25; run -- -p hi; check saved-too-low test "$rc:$started" = 1:0
keep 120 60; run -- usage; check usage-prints-the-saved-one test "$rc:$(grep -c '60%' "$root/out")" = 0:3
: > "$root/args"; reply 40 40 40; run -- usage
check documented-usage-address grep -q 'https://opencode.ai/inference/go/v1/usage' "$root/args"

# The hook: written for the worker, silent while there is enough, stops the call and the turn otherwise.
starts hook-worker-starts
st=$state/default/settings.json
check hook-is-set jq -e '.hooks.PreToolUse | length == 1 and .[0].matcher == "*" and .[0].hooks[0].onFailure == "block"' "$st"
check hooks-cannot-be-switched-off grep -q '"disableAllHooks":false' "$root/claude-args"
command=$(jq -r '.hooks.PreToolUse[0].hooks[0].command' "$st")
hook() { rc=0; env -i PATH="$root/bin:$PATH" HOME="$root/home" STUB="$root" ANTHROPIC_AUTH_TOKEN=go-made-up bash -c "$command" >"$root/out" 2>"$root/err" || rc=$?; }
rm -f "$last"; reply 40 40 40; hook; check hook-allows test "$rc:$(cat "$root/out")" = 0:
rm -f "$last"; reply 91 0 0; hook
check hook-stops jq -e '.continue == false and .hookSpecificOutput.permissionDecision == "deny" and (.stopReason | test("usage limit"))' "$root/out"
keep 30 60; hook; check hook-trusts-a-minute test "$rc:$(cat "$root/out")" = 0:
keep 90 60; hook; check hook-reads-anew-after-a-minute jq -e '.continue == false' "$root/out"
reply 40 40 40; starts hook-is-not-doubled
check still-one-hook jq -e '.hooks.PreToolUse | length == 1' "$st"
exit $fails
