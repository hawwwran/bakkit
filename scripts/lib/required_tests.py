# SPDX-License-Identifier: AGPL-3.0-or-later
"""Whether every test docs/evidence/required-tests.toml lists for a milestone
ran and passed, by the output each kind of test leaves:

    python3 scripts/lib/required_tests.py MILESTONE JUNIT BROWSER HOSTING RUST...

JUNIT is PHPUnit's JUnit report; BROWSER and HOSTING are the output of
scripts/browser-flows and scripts/hosting-checks (a "PASS <check>" line per
check); RUST is the output of one or more `cargo test` runs. A file that does
not exist counts as one in which nothing passed. A test that was renamed
away, deleted, skipped or not run fails, and so does a milestone that
requires nothing: the exit status is 0 only when everything required passed.
"""
import sys
import tomllib
import xml.etree.ElementTree as ET
from pathlib import Path

REQUIRED = Path(__file__).resolve().parents[2] / "docs/evidence/required-tests.toml"
KINDS = {"server": "php", "browser": "browser", "hosting": "hosting"}


def check_lines(path):
    if not Path(path).exists():
        return set()
    return {line[len("PASS "):] for line in Path(path).read_text().splitlines() if line.startswith("PASS ")}


def rust_tests(paths):
    passed = set()
    for path in paths:
        if Path(path).exists():
            for line in Path(path).read_text().splitlines():
                if line.startswith("test ") and line.endswith(" ... ok"):
                    passed.add(line[len("test "):-len(" ... ok")])
    return passed


def php_tests(junit):
    """A test with a data provider is one <testcase> per data set: it passed
    when every one of them did."""
    passed, failed = set(), set()
    if Path(junit).exists():
        for case in ET.parse(junit).iter("testcase"):
            name = case.get("class", "").rsplit("\\", 1)[-1] + "::" + case.get("name", "").split(" with data set ")[0]
            if any(child.tag in ("failure", "error", "skipped") for child in case):
                failed.add(name)
            passed.add(name)
    return passed - failed


def main(milestone, junit, browser, hosting, *rust):
    passed = {"rust": rust_tests(rust), "php": php_tests(junit), "browser": check_lines(browser), "hosting": check_lines(hosting)}
    required = [test for test in tomllib.loads(REQUIRED.read_text())["test"] if test["milestone"] == milestone]
    missing = [test for test in required if test["name"] not in passed[KINDS.get(test["package"], "rust")]]
    for test in missing:
        print(f"required test did not pass: {test['acceptance']} {test['package']} {test['name']}")
    print(f"{len(required) - len(missing)} of {len(required)} required {milestone} tests passed")
    return 1 if missing or not required else 0


if __name__ == "__main__":
    if len(sys.argv) < 5:
        print(__doc__.split("\n\n")[1], file=sys.stderr)
        sys.exit(2)
    sys.exit(main(*sys.argv[1:]))
