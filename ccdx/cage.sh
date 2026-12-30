# Cage settings for Codex: install as ~/.config/caih/cage/codex.sh
# (or $XDG_CONFIG_HOME/caih/cage/codex.sh). The cage sources this file outside
# the cage before a run; it must not be executed on its own.
#
# Codex signs in with ~/.codex/auth.json. Its refresh token works once only,
# so a run in the cage must never hold it: copy the login file with an empty
# .tokens.refresh_token into a folder of its own, show the copy read-only,
# and hand the folder in as CODEX_HOME. Empty, not absent: Codex refuses a
# login file in which the field is missing.

codex_login="$HOME/.codex/auth.json"
[ -f "$codex_login" ] || { echo "cage settings for codex: no login file at $codex_login" >&2; return 1; }

# One folder for every run, written anew each time, so that no copies pile up. A run
# that is still going keeps the file it was given: the new one takes only its name.
codex_auth_dir="${XDG_RUNTIME_DIR:-$HOME/.cache}/caih-codex"
mkdir -p "$codex_auth_dir" && chmod 700 "$codex_auth_dir" || return 1
codex_auth_copy="$codex_auth_dir/auth.json"
python3 -I -c '
import json, os, sys, tempfile
with open(sys.argv[1], encoding="utf-8") as f:
    login = json.load(f)
tokens = login.get("tokens")
if isinstance(tokens, dict):
    tokens["refresh_token"] = ""
fd, new = tempfile.mkstemp(dir=os.path.dirname(sys.argv[2]))  # mode 0600
with os.fdopen(fd, "w", encoding="utf-8") as f:
    json.dump(login, f)
os.replace(new, sys.argv[2])
' "$codex_login" "$codex_auth_copy" || return 1

CODEX_HOME="$codex_auth_dir"
see+=("$codex_auth_copy")
pass+=(CODEX_HOME)
