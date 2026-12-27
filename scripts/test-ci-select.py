"""Example changes and the suites that they must select."""
import io
import json
import os
from pathlib import Path
import runpy
import unittest
from unittest import mock

SCRIPT = Path(__file__).with_name("ci-select.py")
select = runpy.run_path(str(SCRIPT))
SUITES, FILES = select["SUITES"], select["tree"]()
NONE, ALL = set(), set(SUITES)
MIRI = {s for s in SUITES if s.startswith("miri-")}


WORDS = {}


def keys(files, texts, tools=("stable", "nightly")):
    read = lambda path: texts[path] if path in texts else (select["ROOT"] / path).read_text(errors="replace")
    source = select["Tree"](files, read, WORDS)
    return {
        suite: select["key"](suite, source, [tools[0], *([tools[1]] if suite in MIRI else [])])
        for suite in SUITES
    }


BEFORE = keys(FILES, {})


def selected(edit=(), add=(), remove=(), texts=None):
    """Suites whose key changes. Every other suite reuses its pass."""
    files = {p: b for p, b in FILES.items() if p not in remove}
    for path in edit:
        assert path in FILES, path
    files |= {path: f"100644 {len(WORDS)}" for path in (*edit, *add)}
    texts = {path: "" for path in add} | (texts or {})
    after = keys(files, texts)
    return {suite for suite in SUITES if after[suite] != BEFORE[suite]}


class Table(unittest.TestCase):
    def check(self, wanted, **change):
        with self.subTest(change=change):
            self.assertEqual(selected(**change), wanted)

    def test_nothing(self):
        self.check(NONE)

    def test_records(self):
        self.check(NONE, edit=["docs/plan.md"])
        self.check(NONE, edit=["docs/progress.md", "AGENTS.md", "LICENSE-MIT"])
        self.check(NONE, add=["docs/new.md", "perf/new.csv"])
        self.check(NONE, remove=["docs/design.md"])

    def test_records_that_code_reads(self):
        # This page is included in the crate documentation, so it holds doc tests.
        self.check(ALL, edit=["crates/ritsu-http/README.md"])
        self.check(ALL, edit=["perf/baseline/limits.csv"])
        self.check(ALL, add=["docs/new.md", "crates/ritsu/src/new.rs"],
                   texts={"crates/ritsu/src/new.rs": '#[doc = include_str!("../../../docs/new.md")]'})

    def test_everything_that_selects_all(self):
        for path in (".github/workflows/ci.yml", "scripts/check.sh", "scripts/ci-select.py", "scripts/bootstrap.sh",
                     "Cargo.lock", "Cargo.toml", "deny.toml", ".gitignore"):
            self.check(ALL, edit=[path])
        self.check(ALL, add=["rust-toolchain.toml"])
        self.check(ALL, add=["something.unknown"])
        self.check(ALL, add=["crates/new/data.bin"])

    def test_removed_source(self):
        self.check(ALL, remove=["crates/ritsu/src/coop.rs"])

    def test_compilers(self):
        later = keys(FILES, {}, ("later", "nightly"))
        self.assertTrue(all(later[s] != BEFORE[s] for s in SUITES))
        later = keys(FILES, {}, ("stable", "later"))
        self.assertEqual({s for s in SUITES if later[s] != BEFORE[s]}, MIRI)

    def test_mode(self):
        files = FILES | {"scripts/check.sh": FILES["scripts/check.sh"].replace("100644", "100755")}
        self.assertEqual({s for s in SUITES if keys(files, {})[s] != BEFORE[s]},
                         ALL if files != FILES else NONE)


class Passes(unittest.TestCase):
    def test_decision(self):
        names = {"a": "key-a", "b": "key-b"}
        known = lambda name: name == "key-a"
        self.assertEqual(select["decide"](names, known, False), (["b"], ["a"]))
        # A complete run repeats a known pass and still reports that it was known.
        self.assertEqual(select["decide"](names, known, True), (["a", "b"], ["a"]))

    def answer(self, caches):
        environment = {"GITHUB_REPOSITORY": "o/r", "GITHUB_TOKEN": "t", "GITHUB_REF": "refs/pull/1/merge"}
        body = io.BytesIO(json.dumps({"actions_caches": caches}).encode())
        with mock.patch.dict(os.environ, environment), mock.patch("urllib.request.urlopen", return_value=body):
            return select["known_or_run"]("k")

    def test_whose_pass_counts(self):
        self.assertTrue(self.answer([{"key": "k", "ref": "refs/heads/main"}]))
        self.assertTrue(self.answer([{"key": "k", "ref": "refs/pull/1/merge"}]))
        self.assertFalse(self.answer([{"key": "k", "ref": "refs/pull/2/merge"}]))
        # GitHub matches by prefix.
        self.assertFalse(self.answer([{"key": "k-longer", "ref": "refs/heads/main"}]))
        self.assertFalse(self.answer([]))

    def test_no_answer_means_run(self):
        environment = {"GITHUB_REPOSITORY": "o/r", "GITHUB_TOKEN": "t"}
        with mock.patch.dict(os.environ, environment), \
                mock.patch("urllib.request.urlopen", side_effect=OSError), mock.patch("sys.stderr", io.StringIO()):
            self.assertFalse(select["known_or_run"]("k"))


class Coverage(unittest.TestCase):
    def test_every_suite_exists(self):
        text = (select["ROOT"] / "scripts/check.sh").read_text()
        for suite in SUITES:
            self.assertRegex(text, rf"(?m)^  (?:[\w-]+\|)*{suite}(?:\|[\w-]+)*\)$")


if __name__ == "__main__":
    unittest.main()
