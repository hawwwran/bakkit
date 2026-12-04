# SPDX-License-Identifier: AGPL-3.0-or-later
"""P07 for the required tests: scripts/lib/required_tests.py against outputs
made up here from docs/evidence/required-tests.toml. It passes when every
required test passed and fails for each way one can be missing.

    python3 -m unittest discover -s scripts/lib -p 'test_*.py'
"""
import contextlib
import io
import tempfile
import tomllib
import unittest
from pathlib import Path
from xml.sax.saxutils import quoteattr

import required_tests

TESTS = tomllib.loads(required_tests.REQUIRED.read_text())["test"]


def kind(test):
    return required_tests.KINDS.get(test["package"], "rust")


def milestone_with(wanted):
    return next(test["milestone"] for test in TESTS if kind(test) == wanted)


class RequiredTests(unittest.TestCase):
    def setUp(self):
        self.directory = Path(self.enterContext(tempfile.TemporaryDirectory()))

    def run_for(self, milestone, leave_out=None, skip=None):
        """The outputs of a run in which every required test of the
        milestone passed, except `leave_out`, which did not run, and
        `skip`, which PHPUnit skipped."""
        rust, cases, lines = [], [], {"browser": [], "hosting": []}
        for test in TESTS:
            if test["milestone"] != milestone or test is leave_out:
                continue
            if kind(test) == "rust":
                rust.append(f"test {test['name']} ... ok")
            elif kind(test) == "php":
                cls, method = test["name"].split("::")
                inner = "<skipped/>" if test is skip else ""
                cases.append(f"<testcase class={quoteattr('Bakkit\\Tests\\' + cls)} name={quoteattr(method)}>{inner}</testcase>")
            else:
                lines[kind(test)].append(f"PASS {test['name']}")
        files = {
            "junit": f"<testsuites><testsuite>{''.join(cases)}</testsuite></testsuites>",
            "browser": "\n".join(lines["browser"]),
            "hosting": "\n".join(lines["hosting"]),
            "rust": "running\n" + "\n".join(rust) + "\ntest result: ok.\n",
        }
        for name, text in files.items():
            (self.directory / name).write_text(text)
        return self.matcher(milestone, *(str(self.directory / name) for name in files))

    def matcher(self, *arguments):
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            status = required_tests.main(*arguments)
        return status, printed.getvalue()

    def first(self, wanted):
        milestone = milestone_with(wanted)
        return milestone, next(test for test in TESTS if test["milestone"] == milestone and kind(test) == wanted)

    def test_a_run_in_which_every_required_test_passed_passes(self):
        for milestone in sorted({test["milestone"] for test in TESTS}):
            status, printed = self.run_for(milestone)
            self.assertEqual(status, 0, printed)

    def test_a_required_test_that_did_not_run_fails_whatever_its_kind(self):
        for wanted in ("rust", "php", "browser", "hosting"):
            milestone, test = self.first(wanted)
            status, printed = self.run_for(milestone, leave_out=test)
            self.assertEqual(status, 1, wanted)
            self.assertIn(f"required test did not pass: {test['acceptance']} {test['package']} {test['name']}", printed)

    def test_a_skipped_php_test_fails(self):
        milestone, test = self.first("php")
        status, printed = self.run_for(milestone, skip=test)
        self.assertEqual(status, 1)
        self.assertIn(test["name"], printed)

    def test_a_run_that_left_no_output_fails(self):
        missing = str(self.directory / "missing")
        status, _ = self.matcher(milestone_with("rust"), missing, missing, missing, missing)
        self.assertEqual(status, 1)

    def test_a_milestone_that_requires_nothing_fails(self):
        self.run_for(milestone_with("rust"))
        status, printed = self.matcher("M99", *(str(self.directory / name) for name in ("junit", "browser", "hosting", "rust")))
        self.assertEqual(status, 1)
        self.assertIn("0 of 0 required M99 tests passed", printed)


if __name__ == "__main__":
    unittest.main()
