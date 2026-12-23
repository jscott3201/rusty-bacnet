#!/usr/bin/env python3
"""run-python-tests.py runs every module and passes only when all of them do."""
import pathlib
import subprocess
import sys
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).with_name("run-python-tests.py")
PASSING = "import unittest\nclass T(unittest.TestCase):\n    def test_a(self): pass\n"


class RunPythonTests(unittest.TestCase):
    def run_suite(self, modules, *options):
        with tempfile.TemporaryDirectory() as directory:
            for name, source in modules.items():
                pathlib.Path(directory, name).write_text(source, encoding="utf-8")
            return subprocess.run(
                [sys.executable, str(SCRIPT), directory, *options],
                capture_output=True, text=True, check=False)

    def test_every_module_runs_and_the_tests_are_counted(self):
        done = self.run_suite({"test_a.py": PASSING, "test_b.py": PASSING})
        self.assertEqual(done.returncode, 0, done.stdout)
        self.assertIn("Ran 2 tests in 2 modules", done.stdout)

    def test_a_module_can_import_a_helper_beside_it(self):
        done = self.run_suite({"helper.py": "", "test_a.py": "import helper\n" + PASSING})
        self.assertEqual(done.returncode, 0, done.stdout)

    def test_one_failing_module_fails_the_run_and_shows_its_output(self):
        failing = PASSING.replace("pass", "self.fail('seen in the log')")
        done = self.run_suite({"test_a.py": PASSING, "test_b.py": failing})
        self.assertEqual(done.returncode, 1)
        self.assertIn("seen in the log", done.stdout)
        self.assertIn("failed modules: test_b", done.stdout)

    def test_a_module_that_cannot_be_imported_or_dies_fails_the_run(self):
        for source in ("import no_such_module\n",
                       "import os\n" + PASSING.replace("pass", "os._exit(3)")):
            with self.subTest(source=source):
                self.assertEqual(self.run_suite({"test_a.py": source}).returncode, 1)

    def test_a_module_that_runs_no_test_fails_the_run(self):
        self.assertEqual(self.run_suite({"test_a.py": "x = 1\n"}).returncode, 1)

    def test_a_module_that_skips_every_test_passes(self):
        skipping = "import unittest\nraise unittest.SkipTest('not here')\n"
        done = self.run_suite({"test_a.py": skipping})
        self.assertEqual(done.returncode, 0, done.stdout)

    def test_a_hung_module_fails_the_run(self):
        hung = "import time\n" + PASSING.replace("pass", "time.sleep(60)")
        done = self.run_suite({"test_a.py": hung}, "--timeout", "1")
        self.assertEqual(done.returncode, 1)
        self.assertIn("timed out", done.stdout)

    def test_a_directory_without_modules_is_an_error(self):
        self.assertEqual(self.run_suite({"helper.py": ""}).returncode, 2)


if __name__ == "__main__":
    unittest.main()
