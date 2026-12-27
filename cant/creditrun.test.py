#!/usr/bin/env python3
"""Tests of creditrun's pure parts: the cache TTL environment and the cache usage line.

Run with the interpreter of creditrun's venv (it holds claude_agent_sdk):
    ~/.local/share/creditrun/venv/bin/python -I creditrun.test.py
No network, no key, no SDK call.
"""
import asyncio
import importlib.util
import io
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

spec = importlib.util.spec_from_file_location("creditrun", Path(__file__).resolve().with_name("creditrun.py"))
cr = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cr)


class WorkerEnv(unittest.TestCase):
    def setUp(self):
        cr.ORGS = {"work": {}, "team": {"workspace": "wrkspc_example"}}

    def test_default_sets_no_ttl_variable(self):
        env = cr.worker_env("work", "k")
        self.assertEqual(env, {"ANTHROPIC_API_KEY": "k"})

    def test_5m_is_the_same_as_default(self):
        self.assertEqual(cr.worker_env("work", "k", "5m"), cr.worker_env("work", "k"))

    def test_1h_sets_both_buckets(self):
        env = cr.worker_env("work", "k", "1h")
        self.assertEqual(env["CLAUDE_CODE_PROMPT_CACHE_TTL"], "1h")
        self.assertEqual(env["CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL"], "1h")
        self.assertEqual(env["ANTHROPIC_API_KEY"], "k")

    def test_team_org_keeps_its_workspace_header_with_1h(self):
        env = cr.worker_env("team", "k", "1h")
        self.assertTrue(env["ANTHROPIC_CUSTOM_HEADERS"].startswith("anthropic-workspace-id: wrkspc_"))
        self.assertEqual(env["CLAUDE_CODE_PROMPT_CACHE_TTL"], "1h")


MU = {
    "claude-sonnet-5-5": {"inputTokens": 100, "outputTokens": 5000, "cacheReadInputTokens": 900_000,
                          "cacheCreationInputTokens": 90_000, "cacheCreationEphemeral5mInputTokens": 60_000,
                          "cacheCreationEphemeral1hInputTokens": 30_000},
    "claude-haiku-5-5": {"inputTokens": 20, "outputTokens": 10, "cacheReadInputTokens": 0,
                         "cacheCreationInputTokens": 9_880, "cacheCreationEphemeral5mInputTokens": 0,
                         "cacheCreationEphemeral1hInputTokens": 0},
}


class CacheSummary(unittest.TestCase):
    def test_sums_models_and_splits_ttl(self):
        t = cr.cache_summary(MU)
        self.assertEqual(t["fresh"], 120)
        self.assertEqual(t["read"], 900_000)
        self.assertEqual(t["write_1h"], 30_000)
        # the haiku table has no split: its undivided write figure counts as 5m
        self.assertEqual(t["write_5m"], 60_000 + 9_880)
        self.assertEqual(t["out"], 5010)
        self.assertAlmostEqual(t["read_share"], 900_000 / (120 + 69_880 + 30_000 + 900_000), places=3)

    def test_flat_usage_is_the_fallback(self):
        usage = {"input_tokens": 10, "output_tokens": 3, "cache_read_input_tokens": 90,
                 "cache_creation_input_tokens": 100, "cache_creation": {"ephemeral_1h_input_tokens": 100}}
        t = cr.cache_summary({}, usage)
        self.assertEqual((t["fresh"], t["read"], t["write_1h"], t["write_5m"]), (10, 90, 100, 0))

    def test_empty_is_all_zero(self):
        t = cr.cache_summary(None, None)
        self.assertEqual((t["read"], t["read_share"]), (0, 0.0))


class CacheLine(unittest.TestCase):
    def test_line_has_the_numbers(self):
        line = cr.cache_line("r1", cr.cache_summary(MU), "1h")
        self.assertTrue(line.startswith("creditrun: r1 cache ttl=1h read_share=0.9"))
        self.assertIn("write_1h=30000", line)
        self.assertNotIn("WARNING", line)

    def test_warns_when_1h_was_requested_but_not_written(self):
        t = cr.cache_summary({"m": {"inputTokens": 1, "cacheCreationInputTokens": 500}})
        self.assertIn("WARNING", cr.cache_line("r2", t, "1h"))
        self.assertNotIn("WARNING", cr.cache_line("r2", t, "5m"))

    def test_the_summary_line_marker_is_untouched(self):
        # the router parses "cost_usd=" from the final line; the cache line must not contain it
        self.assertNotIn("cost_usd=", cr.cache_line("r3", cr.cache_summary(MU), "5m"))


KEY = "sk-test-not-a-real-key"


class FakeSystem:
    subtype = "init"
    data = {"apiKeySource": "ANTHROPIC_API_KEY"}


class FakeResult:
    def __init__(self, text="done", errors=None, cost=0.5, is_error=False):
        self.result, self.errors, self.total_cost_usd, self.is_error = text, errors, cost, is_error
        self.subtype = "error_during_execution" if is_error else "success"
        self.num_turns, self.model_usage, self.usage = 1, None, None


def run_with(result, max_usd=None):
    async def fake_query(prompt, options):
        yield FakeSystem()
        yield result

    args = SimpleNamespace(model="haiku", cwd=Path("."), org="default", cache_ttl="5m", max_usd=max_usd, name="t")
    out, err = io.StringIO(), io.StringIO()
    with tempfile.TemporaryDirectory() as tmp, mock.patch.multiple(
            cr, query=fake_query, SystemMessage=FakeSystem, ResultMessage=FakeResult, STATE=Path(tmp), ORGS={}), \
            redirect_stdout(out), redirect_stderr(err):
        code = asyncio.run(cr.run(args, "p", KEY))
    return code, out.getvalue(), err.getvalue()


class Run(unittest.TestCase):
    def test_key_is_redacted_in_result_and_errors(self):
        code, out, err = run_with(FakeResult(text=f"saw {KEY}", errors=[f"bad {KEY}"], is_error=True))
        self.assertEqual(code, 1)
        self.assertNotIn(KEY, out + err)
        self.assertIn("saw [redacted]", out)
        self.assertIn("bad [redacted]", err)

    def test_overshoot_of_the_cap_is_exit_1(self):
        code, _, err = run_with(FakeResult(cost=0.5), max_usd=0.4)
        self.assertEqual(code, 1)
        self.assertIn("over the cap", err)
        self.assertIn("exit=error", err)

    def test_cost_at_the_cap_is_ok(self):
        self.assertEqual(run_with(FakeResult(cost=0.5), max_usd=0.5)[0], 0)

    def test_missing_init_message_is_refused(self):
        async def no_init(prompt, options):
            yield FakeResult(cost=0.1)

        args = SimpleNamespace(model="haiku", cwd=Path("."), org="default", cache_ttl="5m", max_usd=None, name="t")
        out, err = io.StringIO(), io.StringIO()
        with tempfile.TemporaryDirectory() as tmp, mock.patch.multiple(
                cr, query=no_init, SystemMessage=FakeSystem, ResultMessage=FakeResult, STATE=Path(tmp), ORGS={}), \
                redirect_stdout(out), redirect_stderr(err):
            code = asyncio.run(cr.run(args, "p", KEY))
        self.assertEqual(code, 1)
        self.assertIn("exit=error", err.getvalue())
        self.assertIn("init", err.getvalue())

        class OtherSystem(FakeSystem):
            subtype = "other"
            data = {}

        async def non_init_first(prompt, options):
            yield OtherSystem()
            yield FakeResult(cost=0.1)

        out, err = io.StringIO(), io.StringIO()
        with tempfile.TemporaryDirectory() as tmp, mock.patch.multiple(
                cr, query=non_init_first, SystemMessage=FakeSystem, ResultMessage=FakeResult, STATE=Path(tmp), ORGS={}), \
                redirect_stdout(out), redirect_stderr(err):
            code = asyncio.run(cr.run(args, "p", KEY))
        self.assertEqual(code, 1)
        self.assertIn("exit=error", err.getvalue())
        self.assertIn("FakeResult", err.getvalue())

        class OauthInit(FakeSystem):
            subtype = "init"
            data = {"apiKeySource": "oauth"}

        async def wrong_key_source(prompt, options):
            yield OauthInit()
            yield FakeResult(cost=0.1)

        out, err = io.StringIO(), io.StringIO()
        with tempfile.TemporaryDirectory() as tmp, mock.patch.multiple(
                cr, query=wrong_key_source, SystemMessage=FakeSystem, ResultMessage=FakeResult, STATE=Path(tmp), ORGS={}), \
                redirect_stdout(out), redirect_stderr(err):
            code = asyncio.run(cr.run(args, "p", KEY))
        self.assertEqual(code, 1)
        self.assertIn("apiKeySource", err.getvalue())

    def test_inherited_anthropic_and_ttl_env_is_cleared(self):
        captured = {}

        async def capture_query(prompt, options):
            captured.update({**os.environ, **options.env})
            yield FakeSystem()
            yield FakeResult(cost=0.1)

        poison = {
            "ANTHROPIC_BASE_URL": "https://other.example",
            "ANTHROPIC_AUTH_TOKEN": "tok",
            "ANTHROPIC_CUSTOM_HEADERS": "x: y",
            "CLAUDE_CODE_PROMPT_CACHE_TTL": "1h",
            "CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL": "1h",
        }
        args = SimpleNamespace(model="haiku", cwd=Path("."), org="default", cache_ttl="5m", max_usd=None, name="t")
        out, err = io.StringIO(), io.StringIO()
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict(os.environ, poison), mock.patch.multiple(
                cr, query=capture_query, SystemMessage=FakeSystem, ResultMessage=FakeResult, STATE=Path(tmp), ORGS={}), \
                redirect_stdout(out), redirect_stderr(err):
            code = asyncio.run(cr.run(args, "p", KEY))
        self.assertEqual(code, 0)
        for name in poison:
            self.assertNotIn(name, captured)
        self.assertEqual(captured["ANTHROPIC_API_KEY"], KEY)

    def test_unknown_cost_fails_spending_cap(self):
        code, _, err = run_with(FakeResult(cost=None), max_usd=0.5)
        self.assertEqual(code, 1)
        self.assertIn("cost_usd=unknown", err)
        self.assertIn("exit=error", err)

    def test_unknown_cost_without_cap_reports_unknown(self):
        code, _, err = run_with(FakeResult(cost=None), max_usd=None)
        self.assertEqual(code, 0)
        self.assertIn("cost_usd=unknown", err)
        self.assertNotIn("cost_usd=0.0000", err)


class MaxUsd(unittest.TestCase):
    def test_only_finite_numbers_above_zero(self):
        for bad in ("0", "-1", "nan", "inf"):
            err = io.StringIO()
            with mock.patch.object(sys, "argv", ["creditrun", "--max-usd", bad, "none.md"]), redirect_stderr(err):
                with self.assertRaises(SystemExit) as stop:
                    cr.main()
            self.assertEqual(stop.exception.code, 2, bad)
            self.assertIn("--max-usd", err.getvalue(), bad)


class ReadKey(unittest.TestCase):
    ROW = {"work": {"key_command": "echo from-row"}}

    def key(self, env):
        with mock.patch.object(cr, "ORGS", self.ROW), mock.patch.dict(os.environ, env):
            for name in {"CREDITRUN_KEY", "CREDITRUN_KEY_COMMAND"} - set(env):
                os.environ.pop(name, None)
            return cr.read_key("work")

    def test_row_without_environment(self):
        self.assertEqual(self.key({}), "from-row")

    def test_environment_key_wins(self):
        self.assertEqual(self.key({"CREDITRUN_KEY": "from-env"}), "from-env")

    def test_environment_command_wins(self):
        self.assertEqual(self.key({"CREDITRUN_KEY_COMMAND": "echo from-env-command"}), "from-env-command")

    def test_environment_key_works_when_orgs_has_no_default(self):
        with mock.patch.object(cr, "ORGS", self.ROW), mock.patch.dict(os.environ, {"CREDITRUN_KEY": "from-env"}):
            os.environ.pop("CREDITRUN_KEY_COMMAND", None)
            self.assertEqual(cr.read_key("default"), "from-env")
        with mock.patch.object(cr, "ORGS", self.ROW), mock.patch.dict(
                os.environ, {"CREDITRUN_KEY_COMMAND": "echo from-env-cmd"}):
            os.environ.pop("CREDITRUN_KEY", None)
            self.assertEqual(cr.read_key("default"), "from-env-cmd")

    def test_explicit_unknown_org_is_still_refused(self):
        err = io.StringIO()
        with mock.patch.object(cr, "ORGS", self.ROW), mock.patch.dict(os.environ, {"CREDITRUN_KEY": "from-env"}), \
                redirect_stderr(err):
            os.environ.pop("CREDITRUN_KEY_COMMAND", None)
            with self.assertRaises(SystemExit) as stop:
                cr.read_key("typo", explicit_org=True)
        self.assertEqual(stop.exception.code, 2)


class SettingsFile(unittest.TestCase):
    def load(self, text):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "cant.toml"
            path.write_text(text)
            with mock.patch.object(cr, "SETTINGS", path):
                return cr.load_settings()

    def test_a_command_is_fine(self):
        self.assertEqual(self.load('default_org = "one"\n'), {"default_org": "one"})

    def test_a_key_is_refused_and_not_shown(self):
        err = io.StringIO()
        with self.assertRaises(SystemExit) as e, redirect_stderr(err):
            self.load('[orgs.one]\nkey_command = "echo sk-ant-made-up"\n')
        self.assertEqual(e.exception.code, 2)
        self.assertNotIn("made-up", err.getvalue())


if __name__ == "__main__":
    unittest.main(verbosity=1)
