#!/usr/bin/env python3
"""creditrun: run one headless worker through the Claude Agent SDK on an API key.

See README.md. Started by the `creditrun` wrapper inside its own venv. The API key is taken at start from the command or variable the user set and handed
only to the SDK child process (options.env); it is never printed or stored.
"""
import argparse
import asyncio
import dataclasses
import json
import math
import os
import re
import subprocess
import sys
import time
import tomllib
from pathlib import Path

from claude_agent_sdk import ClaudeAgentOptions, ResultMessage, SystemMessage, query

HOME = Path.home()
STATE = HOME / ".local/state/creditrun"
SETTINGS = Path(os.environ.get("CANT_SETTINGS") or Path(os.environ.get("XDG_CONFIG_HOME") or HOME / ".config") / "caih/cant.toml")


def load_settings() -> dict:
    try:
        text = SETTINGS.read_text(encoding="utf-8")
        if "sk-ant-" in text:  # the file may be world-readable: it names a command that prints the key, never the key
            print(f"creditrun: {SETTINGS} holds something that looks like an API key; use key_command", file=sys.stderr)
            sys.exit(2)
        return tomllib.loads(text)
    except FileNotFoundError:
        return {}
    except (OSError, ValueError) as e:
        print(f"creditrun: cannot read {SETTINGS}: {e}", file=sys.stderr)
        sys.exit(2)


CONF = load_settings()
# --org name -> {"key_command": command that prints the key, "workspace": workspace id, optional}.
# A key that is not tied to a workspace needs the workspace named on every call.
ORGS: dict = CONF.get("orgs", {})
DEFAULT_ORG = CONF.get("default_org", "default")
MODELS = {
    "haiku": "claude-haiku-5-5",
    "sonnet": "claude-sonnet-5-5",
    "opus": "claude-opus-5-5",
}
KEY_SOURCE = "ANTHROPIC_API_KEY"
SCRUB_ENV = (
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_CUSTOM_HEADERS",
    "CLAUDE_CODE_PROMPT_CACHE_TTL",
    "CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL",
)


def fail(msg: str, code: int = 2) -> "None":
    print(f"creditrun: {msg}", file=sys.stderr)
    sys.exit(code)


def read_key(org: str, explicit_org: bool = False) -> str:
    """The key: CREDITRUN_KEY or CREDITRUN_KEY_COMMAND, else the key_command of `org`."""
    direct = os.environ.pop("CREDITRUN_KEY", "")
    command = os.environ.pop("CREDITRUN_KEY_COMMAND", "")
    if org not in ORGS and (explicit_org or (not (direct or command) and (ORGS or org != "default"))):
        fail(f"unknown --org '{org}' (known: {', '.join(ORGS) or 'default'}; settings file {SETTINGS})")
    if not (direct or command):  # a key given in the environment wins over the row
        command = ORGS.get(org, {}).get("key_command", "")
    if direct:
        return direct
    if not command:
        fail(f"no key: set CREDITRUN_KEY or CREDITRUN_KEY_COMMAND, or name one in {SETTINGS}")
    r = subprocess.run(["bash", "-c", command], capture_output=True, text=True)
    key = r.stdout.strip()
    if r.returncode != 0 or not key:
        fail(f"the key command of --org '{org}' failed (exit {r.returncode})")
    return key


def worker_env(org: str, key: str, cache_ttl: str = "5m") -> dict:
    env = {"ANTHROPIC_API_KEY": key}
    workspace = ORGS.get(org, {}).get("workspace")
    if workspace:
        env["ANTHROPIC_CUSTOM_HEADERS"] = f"anthropic-workspace-id: {workspace}"
    if cache_ttl == "1h":
        # Claude Code asks the API for the 5-minute cache on an API key. A worker that waits on a long command
        # (a CI wait, a queue, a build) for more than five minutes then re-writes its whole context at the
        # write price. The one-hour cache costs more per write but survives those waits. Needs Claude Code
        # v2.1.242 or later (the SDK bundles 2.1.346). One variable per request bucket: the main conversation,
        # and everything else (sub-agents, background helpers).
        env["CLAUDE_CODE_PROMPT_CACHE_TTL"] = "1h"
        env["CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL"] = "1h"
    return env


def cache_summary(model_usage: dict | None, usage: dict | None = None) -> dict:
    """Token counts of one run by kind, summed over every model the run used (sub-agents and helpers included).

    model_usage is the SDK's per-model table (camelCase keys); usage is the flat Messages-API table
    (snake_case) and only serves when the per-model table is empty. read_share = cache reads / all input.
    """
    t = {"fresh": 0, "write_5m": 0, "write_1h": 0, "read": 0, "out": 0}
    for u in (model_usage or {}).values():
        w5 = u.get("cacheCreationEphemeral5mInputTokens", 0) or 0
        w1 = u.get("cacheCreationEphemeral1hInputTokens", 0) or 0
        if not (w5 or w1):  # an older SDK reports one undivided write figure: that is the 5-minute cache
            w5 = u.get("cacheCreationInputTokens", 0) or 0
        t["fresh"] += u.get("inputTokens", 0) or 0
        t["write_5m"] += w5
        t["write_1h"] += w1
        t["read"] += u.get("cacheReadInputTokens", 0) or 0
        t["out"] += u.get("outputTokens", 0) or 0
    if not model_usage and usage:
        cc = usage.get("cache_creation") or {}
        w5 = cc.get("ephemeral_5m_input_tokens", 0) or 0
        w1 = cc.get("ephemeral_1h_input_tokens", 0) or 0
        if not (w5 or w1):
            w5 = usage.get("cache_creation_input_tokens", 0) or 0
        t.update(fresh=usage.get("input_tokens", 0) or 0, write_5m=w5, write_1h=w1,
                 read=usage.get("cache_read_input_tokens", 0) or 0, out=usage.get("output_tokens", 0) or 0)
    total = t["fresh"] + t["write_5m"] + t["write_1h"] + t["read"]
    t["read_share"] = round(t["read"] / total, 3) if total else 0.0
    return t


def cache_line(name: str, t: dict, cache_ttl: str) -> str:
    line = (f"creditrun: {name} cache ttl={cache_ttl} read_share={t['read_share']:.3f} read={t['read']} "
            f"write_5m={t['write_5m']} write_1h={t['write_1h']} fresh={t['fresh']} out={t['out']}")
    if cache_ttl == "1h" and t["write_5m"] and not t["write_1h"]:
        line += " WARNING: 1h requested but only 5m writes were reported"
    return line


def jsonable(msg) -> dict:
    body = dataclasses.asdict(msg) if dataclasses.is_dataclass(msg) else {"repr": repr(msg)}
    return {"_type": type(msg).__name__, **body}


async def run(args, prompt: str, key: str) -> int:
    for var in SCRUB_ENV:
        os.environ.pop(var, None)
    model_id = MODELS[args.model]
    options = ClaudeAgentOptions(
        model=model_id,
        cwd=str(args.cwd),
        permission_mode="bypassPermissions",
        setting_sources=["user", "project", "local"],
        system_prompt={"type": "preset", "preset": "claude_code"},
        tools={"type": "preset", "preset": "claude_code"},
        max_budget_usd=args.max_usd,
        env=worker_env(args.org, key, args.cache_ttl),
    )
    STATE.mkdir(parents=True, exist_ok=True)
    log_path = STATE / f"{args.name}.jsonl"
    result: ResultMessage | None = None
    saw_init = False
    error = None
    gen = query(prompt=prompt, options=options)
    try:
        with open(log_path, "a", encoding="utf-8") as log:
            async for msg in gen:
                line = json.dumps(jsonable(msg), default=repr, ensure_ascii=False)
                log.write(line.replace(key, "[redacted]") + "\n")
                log.flush()
                if isinstance(msg, SystemMessage) and msg.subtype == "init":
                    source = msg.data.get("apiKeySource")
                    if source != KEY_SOURCE:
                        raise RuntimeError(
                            f"init reports apiKeySource={source!r}, expected {KEY_SOURCE!r}; refusing to bill anything else"
                        )
                    saw_init = True
                    print(f"creditrun: {args.name} key_source={source}", file=sys.stderr)
                elif not saw_init and not isinstance(msg, SystemMessage):
                    # Other system messages (hooks) may come before init; nothing is billed by them.
                    raise RuntimeError(
                        f"expected init message with apiKeySource={KEY_SOURCE!r} first, got {type(msg).__name__}; refusing to continue"
                    )
                elif isinstance(msg, ResultMessage):
                    result = msg
    except Exception as e:  # noqa: BLE001 - report every failure as one line
        error = str(e).replace(key, "[redacted]")
    finally:
        await gen.aclose()

    cost = result.total_cost_usd if result is not None else None
    overshoot = args.max_usd is not None and cost is not None and cost > args.max_usd
    cost_unknown = args.max_usd is not None and cost is None
    ok = error is None and saw_init and result is not None and not result.is_error and not overshoot and not cost_unknown
    if result is not None and result.result:
        print(result.result.replace(key, "[redacted]"))
    if error:
        print(f"creditrun: error: {error}", file=sys.stderr)
    elif result is None:
        print("creditrun: error: no result message received", file=sys.stderr)
    elif result.is_error:
        detail = result.subtype + (f" {result.errors}" if getattr(result, "errors", None) else "")
        print(f"creditrun: error: {detail.replace(key, '[redacted]')}", file=sys.stderr)
    if overshoot:
        print(f"creditrun: error: cost estimate {cost:.4f} USD is over the cap of {args.max_usd} USD", file=sys.stderr)
    elif cost_unknown and result is not None and error is None:
        print(f"creditrun: error: cost estimate is unknown; cannot verify cap of {args.max_usd} USD", file=sys.stderr)
    turns = result.num_turns if result else 0
    if result is not None:
        print(cache_line(args.name, cache_summary(result.model_usage, result.usage), args.cache_ttl), file=sys.stderr)
    cost_str = f"{cost:.4f}" if cost is not None else "unknown"
    print(
        f"creditrun: {args.name} model={model_id} cost_usd={cost_str} turns={turns} exit={'ok' if ok else 'error'}",
        file=sys.stderr,
    )
    return 0 if ok else 1


def main() -> int:
    p = argparse.ArgumentParser(
        prog="creditrun",
        description="Run a headless worker through the Claude Agent SDK, billed to the API key.",
    )
    p.add_argument("--model", choices=sorted(MODELS), default="sonnet")
    p.add_argument("--cwd", default=os.environ.get("CREDITRUN_CWD") or CONF.get("cwd", "."),
                   help="working directory (default: CREDITRUN_CWD, else the settings file, else the current one)")
    p.add_argument("--name", help="run name (default: brief file stem + timestamp)")
    p.add_argument("--org", default=None, help="row of the settings file (default: its default_org)")
    p.add_argument("--max-usd", type=float, help="stop the run when its cost estimate passes this")
    p.add_argument("--cache-ttl", choices=["5m", "1h"], default=os.environ.get("CREDITRUN_CACHE_TTL", "5m"),
                   help="prompt-cache lifetime: 5m (default, cheaper writes) or 1h (survives waits of 5 to 60 minutes "
                        "on a long command; writes cost 60 percent more). Default from CREDITRUN_CACHE_TTL")
    p.add_argument("brief", help="file whose text is the prompt")
    args = p.parse_args()
    if args.cache_ttl not in ("5m", "1h"):  # a default taken from the environment is not checked by argparse
        fail(f"CREDITRUN_CACHE_TTL must be 5m or 1h, not '{args.cache_ttl}'")

    if args.max_usd is not None and not (math.isfinite(args.max_usd) and args.max_usd > 0):
        fail(f"--max-usd must be a number above 0, not {args.max_usd}")

    brief = Path(args.brief).expanduser()
    if not brief.is_file():
        fail(f"brief file not found: {brief}")
    prompt = brief.read_text(encoding="utf-8")
    if not prompt.strip():
        fail(f"brief file is empty: {brief}")
    args.cwd = Path(args.cwd).expanduser().resolve()
    if not args.cwd.is_dir():
        fail(f"--cwd is not a directory: {args.cwd}")
    args.name = args.name or f"{brief.stem}-{time.strftime('%Y%m%d-%H%M%S')}"
    if not re.fullmatch(r"[A-Za-z0-9._-]+", args.name):
        fail("--name may only contain letters, digits, '.', '_' and '-'")

    explicit_org = args.org is not None
    args.org = args.org if explicit_org else DEFAULT_ORG
    key = read_key(args.org, explicit_org=explicit_org)
    return asyncio.run(run(args, prompt, key))


if __name__ == "__main__":
    sys.exit(main())
