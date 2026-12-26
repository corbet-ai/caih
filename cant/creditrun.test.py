#!/usr/bin/env python3
"""Tests of creditrun's pure parts: the cache TTL environment and the cache usage line.

Run with the interpreter of creditrun's venv (it holds claude_agent_sdk):
    ~/.local/share/creditrun/venv/bin/python -I creditrun.test.py
No network, no key, no SDK call.
"""
import importlib.util
import sys
import unittest
from pathlib import Path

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


if __name__ == "__main__":
    unittest.main(verbosity=1)
