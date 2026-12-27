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
SUITES, FILES = [*select["SUITES"], *select["CALLS"]], select["tree"]()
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


VERIFIED = {"runtime-proofs", "library-proofs", "models", "liveness", "runtime-controls", "io-controls",
            "storage-controls", "weak-memory"}
WHOLE = {"stable", "features", "macos"}
STRESS = {"stress", "worker-stress"}
RITSU = {"uring", "comparison", "windows", "demo", "counts"} | MIRI - {"miri-memory"} | WHOLE | STRESS


class Table(unittest.TestCase):
    def check(self, wanted, **change):
        with self.subTest(change=change):
            self.assertEqual(selected(**change), wanted)

    def test_nothing(self):
        self.check(NONE)

    def test_records(self):
        self.check(NONE, edit=["docs/plan.md"])
        self.check(NONE, edit=["docs/progress.md", "docs/decisions.md", "docs/proof-guide.md", "docs/memory.md"])
        self.check(NONE, edit=["AGENTS.md", "LICENSE-MIT", "docs/proof-gaps.txt"])
        self.check(NONE, add=["docs/new.md", "perf/new.csv"])
        self.check(NONE, remove=["docs/design.md"])

    def test_records_that_code_reads(self):
        # These pages are included in the crate documentation, so they hold doc tests.
        # The counts measure the HTTP and WebSocket crates.
        for crate in ("http", "ws"):
            self.check(WHOLE | STRESS | {"demo", "counts"}, edit=[f"crates/ritsu-{crate}/README.md"])
        self.check(WHOLE | STRESS | {"demo"}, edit=["crates/ritsu-tls/README.md"])
        self.check({"stable"}, edit=["docs/unsafe-sites.txt"])
        self.check({"uring"}, edit=["perf/uring-recovery-39692a19.txt"])

    def test_one_crate(self):
        # Nothing below the HTTP crate depends on it.
        http = WHOLE | STRESS | {"demo", "counts"}
        self.check(http, edit=["crates/ritsu-http/src/serve.rs"])
        self.check(WHOLE | {"demo"}, edit=["crates/ritsu-demo/src/server.rs"])
        self.check(WHOLE | STRESS, edit=["crates/ritsu-stress/tests/runtime.rs"])
        self.check(http, edit=["fuzz/corpus/" + min(p for p in FILES if p.startswith("fuzz/corpus/"))[12:]])
        # A proof and a benchmark include this file.
        self.check(http | VERIFIED | {"comparison"}, edit=["crates/ritsu-http-proto/src/framing.rs"])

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
        self.check({"comparison", "features", "macos"}, edit=["perf/src/bin/network.rs"])
        self.check({"counts"}, edit=["perf/baseline/src/bin/bench.rs"])
        self.check({"counts"}, edit=["perf/baseline/limits.csv"])

    def test_scripts(self):
        self.check({"liveness"}, edit=["scripts/temporal.sh"])
        self.check({"storage-controls", "weak-memory"}, edit=["crates/verus-memory/check-controls.sh"])
        self.check({"runtime-proofs", "library-proofs", "storage-controls", "weak-memory"}, edit=["crates/verus-memory/check-owner.py"])
        self.check({"uring"}, edit=["scripts/soak-report.py"])
        # Two suites start the proof runner, and one tests it.
        self.check({"runtime-proofs", "library-proofs", "stable"}, edit=["scripts/run-proofs.py"])
        self.check({"runtime-proofs", "library-proofs"}, edit=["scripts/vacancy-proof.py"])
        # A script that a control starts now, although it did not before.
        self.check({"liveness"}, edit=["scripts/temporal.sh"], add=["scripts/brand-new.py"],
                   texts={"scripts/temporal.sh": "python3 scripts/brand-new.py"})
        self.check({"stable"}, edit=["scripts/tcb.py"])
        self.check({"weak-memory"}, edit=["scripts/weak-parallel.sh"])
        self.check({"weak-memory", "models"}, edit=["scripts/memory.sh"])
        self.check({"macos"}, edit=[".github/workflows/macos.yml"])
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

    def test_newer_runs_do_not_count(self):
        runs = [{"id": 7}, {"id": 9}, {"id": 8}]
        self.assertEqual(select["older"](runs, "9"), [{"id": 8}, {"id": 7}])
        self.assertEqual(len(select["older"](runs, None)), 3)

    def test_results_of_a_run(self):
        jobs = [{"name": n, "conclusion": c} for n, c in (
            ("check (stable)", "success"), ("stress / linux (thread)", "failure"), ("stress / linux (worker)", "success"),
            ("demo / load (worker)", "success"), ("demo / load (reactor)", "cancelled"), ("counts", "failure"), ("select", "success"))]
        self.assertEqual(select["outcomes"](jobs), {"stable": "success", "stress": "failure", "demo": "cancelled", "counts": "failure"})

    def test_legs(self):
        names = {"demo-reactor": "passed-demo-reactor-12ab", "demo-worker": "passed-demo-worker-12ab", "macos": "passed-macos-34cd"}
        found = select["calls"](names, ["demo-worker", "macos"])
        self.assertEqual(found, {"demo": {"legs": '["worker"]', "hash": "12ab"}, "macos": {"legs": '[""]', "hash": "34cd"}})
        self.assertEqual(select["calls"](names, []), {})

    def test_called_workflows_exist(self):
        text = (select["ROOT"] / ".github/workflows/ci.yml").read_text()
        for suite in select["CALLS"]:
            if suite != "counts":
                self.assertIn(f"uses: ./.github/workflows/{suite}.yml", text)
                called = (select["ROOT"] / f".github/workflows/{suite}.yml").read_text()
                self.assertIn(f"key: passed-{suite}-", called)
                self.assertNotIn("  push:", called)
            self.assertIn(f"calls)['{suite}']" if suite != "counts" else "calls).counts", text)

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
        for suite in select["SUITES"]:
            self.assertRegex(text, rf"(?m)^  (?:[\w-]+\|)*{suite}(?:\|[\w-]+)*\)$")


if __name__ == "__main__":
    unittest.main()
