#!/usr/bin/env bash
# Offline test of the cage with a made-up harness that tries to get out. Needs bwrap.
set -u
here=$(cd "$(dirname "$0")" && pwd)
command -v bwrap >/dev/null || { echo "SKIP: no bwrap"; exit 0; }
base=${CAGE_TEST_BASE:-$HOME/.cache}; mkdir -p "$base"
t=$(realpath "$(mktemp -d "$base/cage-test.XXXXXX")")
trap 'rm -rf "$t"' EXIT
mkdir -p "$t/home/.ssh" "$t/home/.config/caih/cage" "$t/home/tools" "$t/job" "$t/other"
echo private > "$t/home/.ssh/key"; echo login > "$t/home/login"; echo note > "$t/home/note"; echo mine > "$t/other/file"
cat > "$t/home/tools/probe" <<'STUB'
#!/usr/bin/env bash
echo "pwd=$PWD args=$*"
[ -e "$HOME/.ssh" ] && echo LEAK-ssh
[ -e "$T/other" ] && echo LEAK-other
[ -e "$HOME/.config" ] && echo LEAK-config
echo "secret=${SECRET_TOKEN:-none} key=${PROBE_KEY:-none}"
echo answer > "$T/job/answer" && echo job-writable
echo new > "$HOME/login" && echo login-writable
echo new > "$HOME/note" 2>/dev/null || echo note-read-only
echo x > "$HOME/tools/probe" 2>/dev/null || echo tool-read-only
echo x > /etc/cage-test 2>/dev/null || echo etc-read-only
echo x > "$HOME/left-behind" 2>/dev/null
kill "$OUTSIDE" 2>/dev/null || echo cannot-stop-others
cat "/proc/$OUTSIDE/environ" >/dev/null 2>&1 && echo LEAK-environment
[ "$(readlink /proc/self/cwd)" = "$PWD" ] && echo own-proc-works
exit 7
STUB
chmod +x "$t/home/tools/probe"; cp "$t/home/tools/probe" "$t/home/tools/unknown"
SECRET_TOKEN=made-up sleep 300 & outside=$!
trap 'kill "$outside" 2>/dev/null; rm -rf "$t"' EXIT
cat > "$t/home/.config/caih/cage/probe.sh" <<STUB
see=("$t/home/tools" "$t/home/note"); write=("$t/home/login"); pass=(PROBE_KEY T OUTSIDE)
PROBE_KEY=\$(echo made-up-key); T=$t; OUTSIDE=$outside
STUB
fails=0
check() { if [ "$2" = "$3" ]; then echo "PASS $1"; else echo "FAIL $1: got <$2>, want <$3>"; fails=1; fi; }
has() { if grep -qxF -- "$2" <<<"$out"; then echo "PASS $1"; else echo "FAIL $1: no line <$2>"; fails=1; fi; }
cage() { env -u XDG_CONFIG_HOME -u CAGE_DIR HOME="$t/home" SECRET_TOKEN=made-up "$here/cage" "$@"; }

out=$(cage "$t/job" "$t/home/tools/probe" one "two words" 2>&1); check exit-status "$?" 7
has directory-and-arguments "pwd=$t/job args=one two words"
has only-named-variables "secret=none key=made-up-key"
for l in job-writable login-writable note-read-only tool-read-only etc-read-only cannot-stop-others own-proc-works; do has "$l" "$l"; done
check nothing-leaks "$(grep -c LEAK <<<"$out")" 0
check outside-still-runs "$(kill -0 "$outside" && echo yes)" yes
check answer-kept "$(cat "$t/job/answer")" answer
check login-kept "$(cat "$t/home/login")" new
check home-not-written "$([ -e "$t/home/left-behind" ] && echo written)" ""
check harness-without-settings "$(cage "$t/job" "$t/home/tools/unknown" >/dev/null 2>&1; echo $?)" 125
check relative-directory "$(cd "$t" && cage job "$t/home/tools/probe" >/dev/null 2>&1; echo $?)" 125
check above-home "$(cage "$t" "$t/home/tools/probe" >/dev/null 2>&1; echo $?)" 125
ln -s "$t/other" "$t/link"
check link-as-directory "$(cage "$t/link" "$t/home/tools/probe" >/dev/null 2>&1; echo $?)" 125
echo 'see=("$HOME/not-there")' > "$t/home/.config/caih/cage/probe.sh"
check missing-path "$(cage "$t/job" "$t/home/tools/probe" >/dev/null 2>&1; echo $?)" 125
exit $fails
