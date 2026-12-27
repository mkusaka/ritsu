"""Example changes and the suites that they must select."""
import io
import itertools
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


WORDS, SCANNED, COUNTER = {}, {}, itertools.count()


def keys(files, texts, tools=("stable", "nightly")):
    read = lambda path: texts[path] if path in texts else (select["ROOT"] / path).read_text(errors="replace")
    source = select["Tree"](files, read, WORDS, scanned=SCANNED)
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
    # A changed script keeps its words unless the row gives a new text.
    files |= {path: f"100644 {next(COUNTER)}" for path in (*edit, *add)}
    texts = {path: "" for path in add} | (texts or {})
    after = keys(files, texts)
    return {suite for suite in SUITES if after[suite] != BEFORE[suite]}


VERIFIED = {"runtime-proofs", "library-proofs", "models", "liveness", "runtime-controls", "io-controls", "storage-controls"}
WHOLE = {"stable", "features"}
RITSU = {"uring", "comparison"} | MIRI - {"miri-memory"} | WHOLE


class Table(unittest.TestCase):
    def check(self, wanted, **change):
        with self.subTest(change=change):
            self.assertEqual(selected(**change), wanted)

    def test_nothing(self):
        self.check(NONE)

    def test_records(self):
        self.check(NONE, edit=["docs/plan.md"])
        self.check(NONE, edit=["docs/progress.md", "docs/decisions.md", "AGENTS.md", "LICENSE-MIT", "docs/proof-gaps.txt"])
        self.check(NONE, add=["docs/new.md", "perf/new.csv"])
        self.check(NONE, remove=["docs/design.md"])

    def test_records_that_code_reads(self):
        # These pages are included in the crate documentation, so they hold doc tests.
        for crate in ("http", "tls", "ws"):
            self.check(WHOLE, edit=[f"crates/ritsu-{crate}/README.md"])
        self.check({"stable"}, edit=["docs/unsafe-sites.txt"])
        self.check({"uring"}, edit=["perf/uring-recovery-39692a19.txt"])

    def test_one_crate(self):
        # Nothing below the HTTP crate depends on it.
        self.check(WHOLE, edit=["crates/ritsu-http/src/serve.rs"])
        self.check(WHOLE, edit=["crates/ritsu-demo/src/server.rs"])
        self.check(WHOLE, edit=["crates/ritsu-stress/tests/runtime.rs"])
        self.check(WHOLE, edit=["fuzz/corpus/" + min(p for p in FILES if p.startswith("fuzz/corpus/"))[12:]])
        # A proof and a benchmark include this file.
        self.check(WHOLE | VERIFIED | {"comparison"}, edit=["crates/ritsu-http/src/proto/framing.rs"])

    def test_runtime(self):
        self.check(RITSU | VERIFIED, edit=["crates/ritsu/src/runtime/vacancy.rs"])
        self.check(RITSU, edit=["crates/ritsu/tests/spawn.rs"])
        self.check(RITSU, edit=["crates/ritsu/examples/soak.rs"])
        self.check(RITSU | VERIFIED | {"miri-memory"}, edit=["crates/verus-memory/src/slab.rs"])
        self.check(RITSU | VERIFIED, add=["crates/ritsu/src/new.rs"])
        self.check(RITSU | VERIFIED, remove=["crates/ritsu/src/coop.rs"])

    def test_proofs(self):
        self.check(VERIFIED, edit=["crates/ritsu/proofs/vacancy.rs"])
        self.check(VERIFIED, edit=["crates/verus-memory/irc11/queue.rs"])
        self.check(VERIFIED, add=["crates/verus-async/temporal/new.rs"])
        self.check({"models"}, edit=["crates/ritsu/loom/tests/drain.rs"])

    def test_measurements(self):
        self.check({"comparison", "features"}, edit=["perf/src/bin/network.rs"])
        self.check(NONE, edit=["perf/baseline/src/bin/bench.rs"])

    def test_scripts(self):
        self.check({"liveness"}, edit=["scripts/temporal.sh"])
        self.check({"uring"}, edit=["scripts/soak-report.py"])
        # Two suites start the proof runner, and one tests it.
        self.check({"runtime-proofs", "library-proofs", "stable"}, edit=["scripts/run-proofs.py"])
        self.check({"runtime-proofs", "library-proofs"}, edit=["scripts/vacancy-proof.py"])
        # A script that a control starts now, although it did not before.
        self.check({"liveness"}, edit=["scripts/temporal.sh"], add=["scripts/brand-new.py"],
                   texts={"scripts/temporal.sh": "python3 scripts/brand-new.py"})
        self.check(NONE, edit=[".github/workflows/fuzz.yml", "scripts/fuzz.sh"])

    def test_everything_that_selects_all(self):
        for path in (".github/workflows/ci.yml", "scripts/check.sh", "scripts/ci-select.py", "scripts/bootstrap.sh",
                     "scripts/cached-verus.py", "scripts/proof_inputs.py", "Cargo.lock", "Cargo.toml", "perf/Cargo.lock",
                     "crates/ritsu-http/Cargo.toml", "deny.toml", ".gitignore"):
            self.check(ALL, edit=[path])
        self.check(ALL, add=["rust-toolchain.toml"])
        self.check(ALL, add=["something.unknown"])
        self.check(ALL, add=["crates/ritsu/build.bin"])
        self.check(ALL, add=["scripts/nobody-starts-this.py"])

    def test_compilers(self):
        later = keys(FILES, {}, ("later", "nightly"))
        self.assertTrue(all(later[s] != BEFORE[s] for s in SUITES))
        later = keys(FILES, {}, ("stable", "later"))
        self.assertEqual({s for s in SUITES if later[s] != BEFORE[s]}, MIRI)


class Reports(unittest.TestCase):
    def test_since_when(self):
        runs = [{"id": n, "head_sha": f"c{n}"} for n in range(9, 0, -1)]
        # Run 8 was cancelled, and selection skipped the suite in run 6.
        results = {9: "failure", 8: "cancelled", 7: "failure", 5: "timed_out", 4: "success", 3: "failure"}
        jobs = lambda run: {"a": results[run]} if run in results else {}
        self.assertEqual(select["history"](runs, jobs, {"a"}), ({"a": "c4"}, {"a": "c5"}))
        self.assertEqual(select["history"](runs[:3], jobs, {"a"}), ({}, {"a": "c7"}))

    def test_audit(self):
        read = lambda path: (select["ROOT"] / path).read_text(errors="replace")
        source, root = select["Tree"](FILES, read, WORDS), select["ROOT"]
        log = f"""1 openat(AT_FDCWD, "a", O_RDONLY) = 3<{root}/crates/verus-memory/src/slab.rs>
2 openat(AT_FDCWD</x>, "b", O_RDONLY) = 4<{root}/crates/ritsu/src/../src/coop.rs>
3 openat(AT_FDCWD</x>, "c", O_RDONLY) = 5</usr/lib/c.so>
"""
        self.assertEqual(select["audit"](source, "miri-memory", log), (["crates/ritsu/src/coop.rs"], 2))
        self.assertEqual(select["audit"](source, "stable", log), ([], 2))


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
