#!/usr/bin/env bash
# Offline test of ccdx/cage.sh with a fake home: the copy handed to the cage
# must carry an empty refresh token, and must be mode 0600 in a folder of mode 0700.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
for need in python3 stat; do command -v "$need" >/dev/null || { echo "SKIP: no $need"; exit 0; }; done
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
export HOME="$t/home"
export XDG_RUNTIME_DIR="$t/run"
mkdir -p "$HOME/.codex" "$XDG_RUNTIME_DIR"
cat > "$HOME/.codex/auth.json" <<'JSON'
{"tokens":{"access_token":"keep-this","refresh_token":"drop-this","id_token":"also-keep"},"label":"fake"}
JSON
for _ in 1 2; do  # the second run must not leave a second copy
values=$(bash -c '
set -euo pipefail
. "$1"
printf "home=%s\n" "$CODEX_HOME"
printf "see=%s\n" "${see[0]}"
printf "pass=%s\n" "${pass[*]}"
' _ "$here/cage.sh")
done
field() { grep "^$1=" <<<"$values" | cut -d= -f2-; }
fail() { echo "FAIL $1" >&2; exit 1; }
copy_home=$(field home)
copy=$(field see)
passed=$(field pass)
[ -n "$copy_home" ] && [ -n "$copy" ] || fail "settings printed no CODEX_HOME/see: $values"
[ "$copy" = "$copy_home/auth.json" ] || fail "see is not the copy inside CODEX_HOME: $copy"
[ "$(find "$XDG_RUNTIME_DIR" -type f | wc -l)" = 1 ] || fail "copies pile up"
[ "$passed" = "CODEX_HOME" ] || fail "pass is not CODEX_HOME: $passed"
[ "$(stat -c %a "$copy_home")" = "700" ] || fail "folder mode is $(stat -c %a "$copy_home"), want 700"
[ "$(stat -c %a "$copy")" = "600" ] || fail "copy mode is $(stat -c %a "$copy"), want 600"
python3 - "$copy" "$HOME/.codex/auth.json" <<'PY'
import json, sys
copy = json.load(open(sys.argv[1], encoding="utf-8"))
original = json.load(open(sys.argv[2], encoding="utf-8"))
assert copy["tokens"]["access_token"] == "keep-this", copy
assert copy["tokens"]["refresh_token"] == "", "the field has to be there, and empty"
assert copy["tokens"]["id_token"] == "also-keep", copy
assert copy["label"] == "fake", copy
assert original["tokens"]["refresh_token"] == "drop-this", "the original login file changed"
PY
echo "ok: codex cage copy has an empty refresh token, modes 0700/0600"
