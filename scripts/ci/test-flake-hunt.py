#!/usr/bin/env python3
"""flake-hunt.py fails a stress job on any failing test, and stresses every
crate group in turn."""
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from unittest import mock

HERE = pathlib.Path(__file__).parent
SCRIPT = HERE / "flake-hunt.py"
GROUPS = ("requests", "links", "commands", "rest")

# A stress run as nextest prints it with --status-level slow: the second of
# four iterations fails.
FAILING_LOG = """\
  Stress test iteration 1/4
        FAIL [   0.004s] [2/4] ( 3/3) bacnet-client client::tests::a_reply_in_time
     Summary [   0.031s] 4 stress run iterations: 3 passed, 1 failed
"""
PASSING_LOG = "     Summary [   0.031s] 4 stress run iterations: 4 passed\n"


class Nextest(unittest.TestCase):
    def record(self, log, exit_code):
        """(the script's exit code, the records it wrote)"""
        with tempfile.TemporaryDirectory() as directory:
            out = pathlib.Path(directory)
            (out / "nextest.log").write_text(log, encoding="utf-8")
            done = subprocess.run(
                [sys.executable, str(SCRIPT), "nextest", "--job", "stress", "--out", str(out),
                 "--log", str(out / "nextest.log"), "--exit-code", exit_code],
                capture_output=True, text=True, check=False,
                env={k: v for k, v in os.environ.items() if k != "GITHUB_STEP_SUMMARY"})
            records = out / "failures.jsonl"
            lines = records.read_text(encoding="utf-8").splitlines() if records.exists() else []
            return done.returncode, [json.loads(line) for line in lines]

    def test_a_failing_iteration_fails_the_job_whatever_nextest_exited_with(self):
        for exit_code in ("0", "100"):
            with self.subTest(exit_code=exit_code):
                code, records = self.record(FAILING_LOG, exit_code)
                self.assertEqual(code, 1)
                self.assertEqual(
                    [(r["where"], r["status"], r["test"]) for r in records],
                    [("iteration 2/4", "FAIL", "bacnet-client client::tests::a_reply_in_time")])

    def test_a_run_without_failures_passes(self):
        self.assertEqual(self.record(PASSING_LOG, "0"), (0, []))

    def test_a_run_that_did_not_finish_or_build_fails(self):
        for exit_code, status in (("", "INTERRUPTED"), ("101", "BUILD FAILED")):
            with self.subTest(exit_code=exit_code):
                code, records = self.record("", exit_code)
                self.assertEqual((code, [r["status"] for r in records]), (1, [status]))


class StressGroup(unittest.TestCase):
    def settings(self, group):
        """(exit code, the step outputs)"""
        with tempfile.TemporaryDirectory() as directory:
            output = pathlib.Path(directory, "output")
            output.touch()
            env = {k: v for k, v in os.environ.items() if k != "GITHUB_STEP_SUMMARY"}
            env |= {"PYTHON_ROUNDS": "2", "STRESS_DURATION": "2m", "STRESS_COUNT": "",
                    "STRESS_GROUP": group, "GITHUB_OUTPUT": str(output)}
            done = subprocess.run([sys.executable, str(SCRIPT), "settings"],
                                  capture_output=True, text=True, check=False, env=env)
            lines = output.read_text(encoding="utf-8").splitlines()
            return done.returncode, dict(line.split("=", 1) for line in lines)

    def test_a_named_group_is_stressed_and_an_unknown_one_refused(self):
        code, outputs = self.settings("links")
        self.assertEqual((code, outputs["stress_group"]), (0, "links"))
        self.assertIn("links crates", outputs["description"])
        self.assertEqual(self.settings("servers"), (1, {}))

    def test_four_nights_in_a_row_stress_every_group(self):
        source = SCRIPT.read_text(encoding="utf-8")
        module = {"__name__": "flake_hunt"}
        exec(compile(source, str(SCRIPT), "exec"), module)  # the file name is no module name
        self.assertEqual(module["STRESS_GROUPS"], GROUPS)
        # Across a year's end, where a day-of-year count would break the turn.
        first = datetime(2026, 12, 30, 7, 37, tzinfo=timezone.utc)
        seen = []
        for night in range(4):
            clock = mock.Mock(wraps=datetime)
            clock.now.return_value = first + timedelta(days=night)
            module["datetime"] = clock
            with tempfile.TemporaryDirectory() as directory:
                output = pathlib.Path(directory, "output")
                with mock.patch.dict(os.environ, {
                        "PYTHON_ROUNDS": "20", "STRESS_DURATION": "20m", "STRESS_COUNT": "",
                        "STRESS_GROUP": "tonight", "GITHUB_STEP_SUMMARY": "",
                        "GITHUB_OUTPUT": str(output)}), mock.patch("builtins.print"):
                    module["settings"](None)
                outputs = dict(line.split("=", 1) for line in output.read_text().splitlines())
            seen.append(outputs["stress_group"])
        self.assertCountEqual(seen, GROUPS)

    def test_the_group_script_knows_every_group(self):
        script = (HERE / "native-test-group.sh").read_text(encoding="utf-8")
        for group in GROUPS:
            self.assertIn(f"  hunt-{group}) ", script)


if __name__ == "__main__":
    unittest.main()
