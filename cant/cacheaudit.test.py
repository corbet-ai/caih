#!/usr/bin/env python3
"""Tests of cacheaudit on a made-up day: a run with no cost and two expiries, the only run of its day.

    python3 -I cant/cacheaudit.test.py
"""
import datetime
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().with_name("cacheaudit.py")


def usage(read, write):
    return {"input_tokens": 1, "output_tokens": 1, "cache_read_input_tokens": read, "cache_creation_input_tokens": write}


class OneRunDay(unittest.TestCase):
    def test_no_division_by_nothing(self):
        start = datetime.datetime(2030, 1, 1, 12, tzinfo=datetime.timezone.utc)
        with tempfile.TemporaryDirectory() as home:
            logs = Path(home, ".local/state/creditrun")
            logs.mkdir(parents=True)
            project = Path(home, ".claude/projects/p")
            project.mkdir(parents=True)
            turns, times = [], []
            for i in range(3):  # ten minutes apart: the five-minute cache expires twice
                turns.append({"_type": "AssistantMessage", "message_id": f"m{i}", "model": "claude-haiku-5-5",
                              "content": [], "usage": usage(0, 10_000)})
                stamp = (start + datetime.timedelta(minutes=10 * i)).isoformat()
                times.append({"type": "assistant", "timestamp": stamp, "message": {"id": f"m{i}"}})
            result = {"_type": "ResultMessage", "session_id": "s", "num_turns": 3, "total_cost_usd": 0.0,
                      "duration_ms": 1, "is_error": False, "model_usage": {"claude-haiku-5-5": {
                          "inputTokens": 3, "outputTokens": 3, "cacheReadInputTokens": 0,
                          "cacheCreationInputTokens": 30_000, "costUSD": 0.0}}}
            log = logs / "one.jsonl"
            log.write_text("".join(json.dumps(m) + "\n" for m in turns + [result]))
            os.utime(log, (start.timestamp(), start.timestamp()))
            (project / "s.jsonl").write_text("".join(json.dumps(m) + "\n" for m in times))
            done = subprocess.run([sys.executable, "-I", str(SCRIPT), "2030-01-01"], env={"HOME": home},
                                  capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("others: 0 runs mean cost n/a", done.stdout)
        self.assertIn("(n/a of their cost)", done.stdout)

    def test_1h_writes_are_not_double_counted_or_mispriced(self):
        start = datetime.datetime(2030, 1, 2, 12, tzinfo=datetime.timezone.utc)
        with tempfile.TemporaryDirectory() as home:
            logs = Path(home, ".local/state/creditrun")
            logs.mkdir(parents=True)
            project = Path(home, ".claude/projects/p")
            project.mkdir(parents=True)
            turns = [
                {"_type": "AssistantMessage", "message_id": "m0", "model": "claude-haiku-5-5",
                 "content": [], "usage": {
                     "input_tokens": 1, "output_tokens": 1, "cache_read_input_tokens": 0,
                     "cache_creation_input_tokens": 10_000,
                     "cache_creation": {"ephemeral_1h_input_tokens": 10_000}}},
                {"_type": "AssistantMessage", "message_id": "m1", "model": "claude-haiku-5-5",
                 "content": [], "usage": {
                     "input_tokens": 1, "output_tokens": 1, "cache_read_input_tokens": 10_001,
                     "cache_creation_input_tokens": 0}},
            ]
            times = [
                {"type": "assistant", "timestamp": start.isoformat(), "message": {"id": "m0"}},
                {"type": "assistant", "timestamp": (start + datetime.timedelta(minutes=1)).isoformat(),
                 "message": {"id": "m1"}},
            ]
            result = {"_type": "ResultMessage", "session_id": "s1h", "num_turns": 2, "total_cost_usd": 0.01,
                      "duration_ms": 1, "is_error": False, "model_usage": {"claude-haiku-5-5": {
                          "inputTokens": 2, "outputTokens": 2, "cacheReadInputTokens": 10_001,
                          "cacheCreationInputTokens": 10_000, "cacheCreationEphemeral5mInputTokens": 0,
                          "cacheCreationEphemeral1hInputTokens": 10_000, "costUSD": 0.01}}}
            log = logs / "onehour.jsonl"
            log.write_text("".join(json.dumps(m) + "\n" for m in turns + [result]))
            os.utime(log, (start.timestamp(), start.timestamp()))
            (project / "s1h.jsonl").write_text("".join(json.dumps(m) + "\n" for m in times))
            done = subprocess.run([sys.executable, "-I", str(SCRIPT), "2030-01-02"], env={"HOME": home},
                                  capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertNotIn("cause=", done.stdout)
        self.assertIn("saving=$0.00", done.stdout)

    def test_reused_run_name_keeps_only_last_run_messages(self):
        start = datetime.datetime(2030, 1, 3, 12, tzinfo=datetime.timezone.utc)
        with tempfile.TemporaryDirectory() as home:
            logs = Path(home, ".local/state/creditrun")
            logs.mkdir(parents=True)
            msgs = [
                {"_type": "SystemMessage", "subtype": "init"},
                {"_type": "AssistantMessage", "message_id": "a1", "model": "claude-haiku-5-5",
                 "content": [], "usage": usage(0, 1000)},
                {"_type": "AssistantMessage", "message_id": "a2", "model": "claude-haiku-5-5",
                 "content": [], "usage": usage(1000, 0)},
                {"_type": "ResultMessage", "session_id": "old", "num_turns": 2, "total_cost_usd": 0.1,
                 "duration_ms": 1, "is_error": False, "model_usage": {"claude-haiku-5-5": {
                     "inputTokens": 2, "outputTokens": 2, "cacheReadInputTokens": 1000,
                     "cacheCreationInputTokens": 1000, "costUSD": 0.1}}},
                {"_type": "SystemMessage", "subtype": "init"},
                {"_type": "AssistantMessage", "message_id": "b1", "model": "claude-haiku-5-5",
                 "content": [], "usage": usage(0, 500)},
                {"_type": "ResultMessage", "session_id": "new", "num_turns": 1, "total_cost_usd": 0.05,
                 "duration_ms": 1, "is_error": False, "model_usage": {"claude-haiku-5-5": {
                     "inputTokens": 1, "outputTokens": 1, "cacheReadInputTokens": 0,
                     "cacheCreationInputTokens": 500, "costUSD": 0.05}}},
            ]
            log = logs / "shared.jsonl"
            log.write_text("".join(json.dumps(m) + "\n" for m in msgs))
            os.utime(log, (start.timestamp(), start.timestamp()))
            done = subprocess.run([sys.executable, "-I", str(SCRIPT), "2030-01-03"], env={"HOME": home},
                                  capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("shared haiku-5-5 1 1 0 ", done.stdout)

    def test_none_total_cost_usd_reports_unknown(self):
        start = datetime.datetime(2030, 1, 4, 12, tzinfo=datetime.timezone.utc)
        with tempfile.TemporaryDirectory() as home:
            logs = Path(home, ".local/state/creditrun")
            logs.mkdir(parents=True)
            msgs = [
                {"_type": "AssistantMessage", "message_id": "m0", "model": "claude-haiku-5-5",
                 "content": [], "usage": usage(0, 1000)},
                {"_type": "ResultMessage", "session_id": "nonecost", "num_turns": 1, "total_cost_usd": None,
                 "duration_ms": 1, "is_error": False, "model_usage": {"claude-haiku-5-5": {
                     "inputTokens": 1, "outputTokens": 1, "cacheReadInputTokens": 0,
                     "cacheCreationInputTokens": 1000, "costUSD": None}}},
            ]
            log = logs / "nonecost.jsonl"
            log.write_text("".join(json.dumps(m) + "\n" for m in msgs))
            os.utime(log, (start.timestamp(), start.timestamp()))
            done = subprocess.run([sys.executable, "-I", str(SCRIPT), "2030-01-04"], env={"HOME": home},
                                  capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("unknown", done.stdout)


if __name__ == "__main__":
    unittest.main(verbosity=1)
