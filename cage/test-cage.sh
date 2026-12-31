#!/usr/bin/env bash
# Offline test of the cage with a made-up harness that tries to get out. Needs bwrap, pasta and a way out
# of this machine (a default route); nothing outside is called.
set -u
here=$(cd "$(dirname "$0")" && pwd)
skip_rc=0; skip_tag=SKIP; [ "${CAGE_REQUIRE:-0}" = 1 ] && { skip_rc=1; skip_tag=FAIL; }
for need in bwrap pasta ip nsenter; do command -v "$need" >/dev/null || { echo "$skip_tag: no $need"; exit "$skip_rc"; }; done
ip -4 route show default | grep -q . || { echo "$skip_tag: no default route"; exit "$skip_rc"; }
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
env | grep -q BASH_FUNC && echo LEAK-function
python3 -I - "$PORT" "$NAME" <<'PY'
import errno, socket, sys
def tries(what, family, address, want_errno=None):
    s = socket.socket(family)
    s.settimeout(3)
    try:
        s.connect(address)
        print("LEAK-" + what)
    except OSError as e:
        if want_errno is None or e.errno == want_errno:
            print("closed-" + what)
        else:
            print(f"unexpected-{what}-errno-{e.errno}")
tries("loopback", socket.AF_INET, ("127.0.0.1", int(sys.argv[1])))
tries("abstract-socket", socket.AF_UNIX, chr(0) + sys.argv[2])
tries("private-network", socket.AF_INET, ("192.168.0.1", 80), errno.EHOSTUNREACH)
PY
# The error number alone could also be the answer of a router further on: the route itself has to refuse.
ip -4 route get 192.168.0.1 2>&1 | grep -q "No route to host" && echo no-route-to-private-network
ip -4 route | grep -q '^default' && echo way-out
touch "$T/job/ran"
exit 7
STUB
chmod +x "$t/home/tools/probe"; cp "$t/home/tools/probe" "$t/home/tools/unknown"
SECRET_TOKEN=made-up sleep 300 & outside=$!
python3 -I - "$t/port" "cage-test-$$" <<'PY' &
import os, socket, sys, time
a = socket.create_server(("127.0.0.1", 0))
b = socket.socket(socket.AF_UNIX)
b.bind(chr(0) + sys.argv[2])
b.listen()
open(sys.argv[1] + ".new", "w").write(str(a.getsockname()[1]))
os.rename(sys.argv[1] + ".new", sys.argv[1])
time.sleep(300)
PY
listener=$!
for _ in $(seq 50); do [ -s "$t/port" ] && break; sleep 0.1; done; port=$(cat "$t/port")
trap 'kill "$outside" "$listener" 2>/dev/null; rm -rf "$t"' EXIT
cat > "$t/home/.config/caih/cage/probe.sh" <<STUB
program=$t/home/tools/probe; see=("$t/home/tools" "$t/home/note"); write=("$t/home/login"); pass=(PROBE_KEY T OUTSIDE PORT NAME)
PORT=$port; NAME=cage-test-$$
PROBE_KEY=\$(echo made-up-key); T=$t; OUTSIDE=$outside
STUB
fails=0
check() { if [ "$2" = "$3" ]; then echo "PASS $1"; else echo "FAIL $1: got <$2>, want <$3>"; fails=1; fi; }
has() { if grep -qxF -- "$2" <<<"$out"; then echo "PASS $1"; else echo "FAIL $1: no line <$2>"; fails=1; fi; }
leaky() { :; }; export -f leaky
cage() { env -u XDG_CONFIG_HOME -u CAGE_DIR HOME="$t/home" SECRET_TOKEN=made-up "$here/cage" "$@"; }

out=$(cage "$t/job" "$t/home/tools/probe" one "two words" 2>&1); check exit-status "$?" 7
has directory-and-arguments "pwd=$t/job args=one two words"
has only-named-variables "secret=none key=made-up-key"
for l in job-writable login-writable note-read-only tool-read-only etc-read-only cannot-stop-others own-proc-works closed-loopback closed-abstract-socket closed-private-network no-route-to-private-network way-out; do has "$l" "$l"; done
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
refused() { local got; rm -f "$t/job/ran"; got=$("${@:2}" >/dev/null 2>&1; echo $?); check "$1" "$got$([ -e "$t/job/ran" ] && echo " and it ran")" 125; }
mkdir -p "$t/home/tools/sub" "$t/elsewhere"; cp "$t/home/tools/probe" "$t/elsewhere/probe"
refused same-name-elsewhere cage "$t/job" "$t/elsewhere/probe"
refused directory-inside-see cage "$t/home/tools/sub" "$t/home/tools/probe"
refused directory-holds-settings cage "$t/home/.config" "$t/home/tools/probe"
mkdir -p "$t/real" "$t/linked"; mv "$t/home/.config/caih/cage" "$t/real/cage"; ln -s "$t/real/cage" "$t/linked/cage"; ln -s "$t/linked/cage" "$t/home/.config/caih/cage"
refused directory-holds-link-to-settings cage "$t/linked" "$t/home/tools/probe"
# A link in DIR on the way to the settings, left again by "..", and one from the settings file itself.
mkdir -p "$t/real/sub/deep" "$t/direct"; ln -s "$t/real/sub/deep" "$t/job/lnk"; ln -s "$t/real/cage/probe.sh" "$t/job/set"; ln -s "$t/job/set" "$t/direct/probe.sh"
# A device is there when it is named, and only a character device below /dev can be.
printf '#!/usr/bin/env bash\nif [ -c "$1" ]; then echo there; else echo absent; fi\n' > "$t/home/tools/looks"; chmod +x "$t/home/tools/looks"
looks() { printf 'program=%s; see=("%s"); dev=(%s)\n' "$t/home/tools/looks" "$t/home/tools" "$1" > "$t/real/cage/looks.sh"; cage "$t/job" looks "$2" 2>&1; }
device=''; for p in /dev/tty0 /dev/kvm /dev/fuse /dev/dri/renderD128; do if [ -c "$p" ]; then device=$p; break; fi; done
if [ -n "$device" ]; then
  check device-not-named "$(looks '' "$device")" absent
  check device-named "$(looks "$device" "$device")" there
fi
for p in /etc/passwd /dev/../etc/passwd /dev /dev/fd /dev/not-there; do looks "$p" "$p" >/dev/null; check "no-device $p" $? 125; done
rm "$t/real/cage/looks.sh"
refused link-left-by-dots env CAGE_DIR="$t/job/lnk/../../cage" HOME="$t/home" "$BASH" "$here/cage" "$t/job" probe
refused settings-file-through-dir env CAGE_DIR="$t/direct" HOME="$t/home" "$BASH" "$here/cage" "$t/job" probe
rm "$t/job/lnk" "$t/job/set"
check settings-through-links "$(cage "$t/job" probe one >/dev/null 2>&1; echo $?)" 7
refused directory-holds-the-cage cage "$here" "$t/home/tools/probe"
mkdir "$t/bin"; printf '#!/bin/sh\ntouch "%s"\n' "$t/job/ran" > "$t/bin/bash"; chmod +x "$t/bin/bash"; cp "$t/bin/bash" "$t/job/bash"
cp "$t/bin/bash" "$t/bin/realpath"
refused directory-on-path env PATH="$t/bin:$PATH" HOME="$t/home" CAGE_DIR="$t/real/cage" "$BASH" "$here/cage" "$t/bin" probe
# The same behind a link and in another spelling, with a program the cage itself uses: it must not run even once.
printf '#!/bin/sh\ntouch "%s"\nexec /usr/bin/realpath "$@"\n' "$t/early" > "$t/job/realpath"; chmod +x "$t/job/realpath"; ln -s job "$t/to-job"
for spelled in "$t/to-job" "$t//job" "$t/bin/../job"; do
  refused "directory-on-path ${spelled#"$t"}" env PATH="$spelled:$PATH" HOME="$t/home" CAGE_DIR="$t/real/cage" "$BASH" "$here/cage" "$t/job" probe
done
check nothing-ran-before-the-check "$([ -e "$t/early" ] && echo ran)" ""; rm "$t/job/realpath" "$t/to-job"
printf '#!/bin/sh\ntouch "%s"\n' "$t/job/foreign" > "$t/job/bash"
got=$(cd "$t/job"; env PATH=".::$PATH" HOME="$t/home" CAGE_DIR="$t/real/cage" "$BASH" "$here/cage" "$t/job" probe >/dev/null 2>&1; echo $?)
check no-foreign-shell "$got$([ -e "$t/job/foreign" ] && echo " foreign")" 7; rm -f "$t/job/bash"
# Every address of this machine is closed, with lan=1 too. Needs a second one besides that of the default route.
main=$(ip -4 -j route get 1.1.1.1 | python3 -I -c 'import json,sys; print(json.load(sys.stdin)[0]["prefsrc"])')
second=$(ip -4 -j addr | python3 -I -c 'import json,sys; print(next((a["local"] for l in json.load(sys.stdin) for a in l["addr_info"] if a["local"] != sys.argv[1] and not a["local"].startswith("127.")), ""))' "$main")
if [ -n "$second" ]; then
  python3 -I -c 'import socket,sys,time; s=socket.create_server((sys.argv[1],0)); open(sys.argv[2],"w").write(str(s.getsockname()[1])); time.sleep(60)' "$second" "$t/port2" & other=$!
  for _ in $(seq 50); do [ -s "$t/port2" ] && break; sleep 0.1; done
  printf '#!/usr/bin/env bash\nexec 3<>"/dev/tcp/%s/%s" && exit 9; exit 8\n' "$second" "$(cat "$t/port2")" > "$t/home/tools/dial"; chmod +x "$t/home/tools/dial"
  printf 'program=%q; see=(%q); lan=1\n' "$t/home/tools/dial" "$t/home/tools" > "$t/real/cage/dial.sh"
  check second-address-open-outside "$(bash "$t/home/tools/dial" 2>/dev/null; echo $?)" 9
  check second-address-closed-inside "$(cage "$t/job" dial 2>/dev/null; echo $?)" 8
  kill "$other"
else echo "SKIP second-address: this machine has one address"; fi
refused shared-directory cage /tmp "$t/home/tools/probe"
refused system-directory cage /usr/lib "$t/home/tools/probe"
# Without a network of its own the harness never starts, neither when connecting fails nor when start.py is killed.
mkdir "$t/fake"; printf '#!/bin/sh\nexit 1\n' > "$t/fake/pasta"; chmod +x "$t/fake/pasta"
refused no-network-no-start env PATH="$t/fake:$PATH" HOME="$t/home" CAGE_DIR="$t/home/.config/caih/cage" "$here/cage" "$t/job" probe
printf '#!/bin/sh\ntouch "%s"\nkill -9 "$PPID"\n' "$t/connecting" > "$t/fake/pasta"
env PATH="$t/fake:$PATH" HOME="$t/home" CAGE_DIR="$t/home/.config/caih/cage" "$here/cage" "$t/job" probe >/dev/null 2>&1; sleep 1
check killed-starter-no-start "$([ -e "$t/connecting" ] && echo connecting)$([ -e "$t/job/ran" ] && echo ran)" connecting
# Killed from outside while the harness runs: the harness ends too.
printf '#!/usr/bin/env bash\nwhile :; do echo x >> "%s"; sleep 0.1; done\n' "$t/job/beat" > "$t/home/tools/loop"; chmod +x "$t/home/tools/loop"
printf 'program=%q; see=(%q)\n' "$t/home/tools/loop" "$t/home/tools" > "$t/home/.config/caih/cage/loop.sh"
env -u XDG_CONFIG_HOME -u CAGE_DIR HOME="$t/home" "$here/cage" "$t/job" loop >/dev/null 2>&1 & runs=$!  # directly: $! has to be the cage itself
for _ in $(seq 100); do [ -s "$t/job/beat" ] && break; sleep 0.1; done
{ kill -9 "$runs"; wait "$runs"; } 2>/dev/null; sleep 0.5; before=$(wc -c < "$t/job/beat"); sleep 0.5
check killed-starter-ends-the-harness "$([ "$before" -gt 0 ] && [ "$(wc -c < "$t/job/beat")" = "$before" ] && echo ended)" ended
printf 'program=%q; see=("$HOME/not-there")\n' "$t/home/tools/probe" > "$t/home/.config/caih/cage/probe.sh"
# A home that is reached through a link: the settings name their files by it.
printf '#!/usr/bin/env bash\n[ -r "$HOME/tools/probe" ] && exit 7; exit 6\n' > "$t/home/tools/athome"; chmod +x "$t/home/tools/athome"; ln -s home "$t/home-link"
printf 'program="$HOME/tools/athome"; see=("$HOME/tools")\n' > "$t/home/.config/caih/cage/athome.sh"
check home-through-a-link "$(env -u XDG_CONFIG_HOME -u CAGE_DIR HOME="$t/home-link" "$here/cage" "$t/job" athome >/dev/null 2>&1; echo $?)" 7
check missing-path "$(cage "$t/job" "$t/home/tools/probe" >/dev/null 2>&1; echo $?)" 125
# What it can start, and why it did not: a caller must be able to tell a refusal from a harness that failed.
check list-of-harnesses "$(cage --list | grep -vx dial | sort | paste -sd' ')" "athome loop probe"
check list-without-settings "$(CAGE_DIR="$t/nowhere" HOME="$t/home" "$here/cage" --list; echo $?)" 0
why() { rm -f "$t/why"; CAGE_REFUSAL="$t/why" cage "$t/job" "$@" >/dev/null 2>&1; echo "$? $(cat "$t/why" 2>/dev/null)"; }
settings=$t/home/.config/caih/cage
check why-no-settings "$(why unknown)" "125 no settings for unknown ($settings/unknown.sh)"
check why-missing-path "$(why probe)" "125 see: no such path: $t/home/not-there"
printf 'program=%q; false; see=()\n' "$t/home/tools/probe" > "$settings/broken.sh"
check why-failed-settings "$(why broken)" "1 the settings or the preparation failed (status 1)"
# The harness knows neither the variable nor the file, and its own 125 with our words on stderr is no refusal.
printf '#!/usr/bin/env bash\necho "cage: made up" >&2; [ -z "${CAGE_REFUSAL:-}" ] || echo seen > "%s"; exit 125\n' "$t/job/seen" > "$t/home/tools/fake"; chmod +x "$t/home/tools/fake"
printf 'program=%q; see=(%q)\n' "$t/home/tools/fake" "$t/home/tools" > "$settings/fake.sh"
check harness-cannot-refuse "$(why fake)$([ -e "$t/job/seen" ] && echo seen)" "125 "
printf '#!/bin/sh\nexit 1\n' > "$t/fake/pasta"
check why-no-network "$(PATH="$t/fake:$PATH" why loop | cut -c1-32)" "125 no network for the cage: Com"
# One private address opened: that one has a way, its neighbour has none. This machine cannot be named.
# 192.0.2.1 stands for the internet, 169.254.53.53 is the name service.
printf '#!/usr/bin/env bash\nfor a in 192.168.0.1 192.168.0.2 192.0.2.1 169.254.53.53; do ip -4 route get "$a" >/dev/null 2>&1 && echo "way-$a" || echo "closed-$a"; done\ngrep -c . /etc/hosts\n' > "$t/home/tools/ways"; chmod +x "$t/home/tools/ways"
printf 'program=%q; see=(%q); reach=(192.168.0.1)\n' "$t/home/tools/ways" "$t/home/tools" > "$settings/ways.sh"
check one-address-opened "$(cage "$t/job" ways 2>/dev/null | head -n 4 | paste -sd' ')" "way-192.168.0.1 closed-192.168.0.2 way-192.0.2.1 way-169.254.53.53"
# The same with nothing beside it: no internet, no name service, and no name but those of `reach` (none here, an address needs none).
printf 'program=%q; see=(%q); reach=(192.168.0.1); only=1\n' "$t/home/tools/ways" "$t/home/tools" > "$settings/ways.sh"
check one-address-and-nothing-else "$(cage "$t/job" ways 2>/dev/null | paste -sd' ')" "way-192.168.0.1 closed-192.168.0.2 closed-192.0.2.1 closed-169.254.53.53 1"
printf 'program=%q; see=(%q); only=1\n' "$t/home/tools/ways" "$t/home/tools" > "$settings/ways.sh"
check nothing-at-all "$(cage "$t/job" ways 2>/dev/null | grep -c '^closed-')" 4
printf 'program=%q; see=(%q); only=yes\n' "$t/home/tools/ways" "$t/home/tools" > "$settings/ways.sh"
check why-a-slip-in-only "$(why ways)" "125 only is 1 or not set, not yes"
printf 'program=%q; see=(%q); lan=1; only=1\n' "$t/home/tools/ways" "$t/home/tools" > "$settings/ways.sh"
check why-both "$(why ways)" "125 lan and only exclude each other"
printf 'program=%q; see=(%q); reach=(nowhere.invalid)\n' "$t/home/tools/ways" "$t/home/tools" > "$settings/ways.sh"
check why-no-address "$(why ways | sed 's/address: .*/address/')" "125 no network for the cage: a host of reach has no address"
printf 'program=%q; see=(%q); reach=(%q)\n' "$t/home/tools/ways" "$t/home/tools" "$main" > "$settings/ways.sh"
check why-reach-this-machine "$(why ways)" "125 no network for the cage: reach names this machine: $main"
exit $fails
