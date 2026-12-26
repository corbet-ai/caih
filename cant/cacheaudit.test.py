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


if __name__ == "__main__":
    unittest.main(verbosity=1)
