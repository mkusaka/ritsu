"""Example changes and the suites that they must select."""
import io
import itertools
import json
import os
import re
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

SCRIPT = Path(__file__).with_name("ci-select.py")
select = runpy.run_path(str(SCRIPT))
SUITES, FILES = [*select["SUITES"]], select["tree"]()
MIRI = {s for s in SUITES if s.startswith("miri-")}
NIGHTLY = MIRI | {"fuzz"}
# These suites run for every push. Their keys decide nothing.
EVERY_TIME = {s for s in SUITES if "always" in select["SUITES"][s]}
NONE, ALL = set(), set(SUITES) - EVERY_TIME


WORDS, SCANNED, COUNTER = {}, {}, itertools.count()


def keys(files, texts, tools=("stable", "nightly")):
    read = lambda path: texts[path] if path in texts else (select["ROOT"] / path).read_text(errors="replace")
    source = select["Tree"](files, read, WORDS, scanned=SCANNED)
    return {
        suite: select["key"](suite, source, [tools[0], *([tools[1]] if suite in NIGHTLY else [])])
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
    return {suite for suite in SUITES if after[suite] != BEFORE[suite]} - EVERY_TIME


VERIFIED = {"runtime-proofs", "library-proofs", "models", "liveness", "runtime-controls", "io-controls",
            "storage-controls", "weak-even", "weak-odd"}
WEAK = {"weak-even", "weak-odd"}
COMPILED = {"atomic-cuts", "genmc", "weak-loom"}
DEMO = {"demo-2", "demo-4"}
# The files of a suite with watches decide. An unknown file does not start it.
WATCHING = {s for s in SUITES if "watches" in select["SUITES"][s]}
WHOLE = {"stable", "features", "macos"}
STRESS = {"stress-thread", "stress-worker", "worker-stress"}
# The moving core's HTTP debug fixture adds a dev dependency on these libraries.
DEBUG_HTTP = {"miri-proto", "weak-loom"}
RITSU = {"fuzz", "uring", "comparison", "windows", "counts"} | DEMO | MIRI - {"miri-memory"} | WHOLE | STRESS


class Table(unittest.TestCase):
    def check(self, wanted, **change):
        with self.subTest(change=change):
            self.assertEqual(selected(**change), wanted)

    def test_nothing(self):
        self.check(NONE)

    def test_similarity_key_tracks_production_sources(self):
        files = FILES | {"crates/ritsu-http/src/h2/api.rs": "100644 changed"}
        self.assertNotEqual(keys(files, {})["similar"], BEFORE["similar"])

    def test_records(self):
        self.check(NONE, edit=["docs/plan.md"])
        self.check(NONE, edit=["docs/progress.md", "docs/decisions.md", "docs/proof-guide.md", "docs/memory.md"])
        self.check(NONE, edit=["AGENTS.md", "docs/proof-gaps.txt", "scripts/similar.txt"])
        for path in ("LICENSE-MIT", "crates/ritsu/LICENSE-APACHE", "crates/ritsu/README.md",
                     "scripts/packages.sh", "scripts/consumer.py", "scripts/consumer.rs"):
            self.check({"stable"}, edit=[path])
        self.check(NONE, add=["docs/new.md", "perf/new.csv"])
        self.check(NONE, remove=["docs/design.md"])

    def test_records_that_code_reads(self):
        # These pages are included in the crate documentation, so they hold doc tests.
        # The counts measure the HTTP and WebSocket crates.
        both = WHOLE | STRESS | DEMO | {"counts", "fuzz", "windows"}
        self.check(both | DEBUG_HTTP | {"miri-io"}, edit=["crates/ritsu-http/README.md"])
        self.check(both, edit=["crates/ritsu-ws/README.md"])
        self.check(WHOLE | STRESS | DEMO | {"fuzz", "windows"}, edit=["crates/ritsu-tls/README.md"])
        self.check({"stable"}, edit=["docs/unsafe-sites.txt"])
        self.check({"uring"}, edit=["perf/uring-recovery-39692a19.txt"])

    def test_one_crate(self):
        # The Windows build tracks ritsu-compat's Cargo dependency closure, including dev dependencies.
        http = WHOLE | STRESS | DEMO | {"counts", "fuzz", "windows"}
        http_links = {"library-proofs", "runtime-proofs"}
        self.check(WHOLE | http_links | {"fuzz", "windows"}, edit=["crates/ritsu-compat/src/tokio_io.rs"])
        self.check(http | http_links | DEBUG_HTTP | {"miri-io"}, edit=["crates/ritsu-http/src/serve.rs"])
        # The arena input inventory names mod.rs. Proof selection follows the
        # same basename conservatively through h2/mod.rs to its test pipeline.
        self.check(http | http_links | DEBUG_HTTP | {"miri-io"}, edit=["crates/ritsu-http/src/h2/pipeline.rs"])
        # The suite selector conservatively matches the HTTP server.rs by basename.
        self.check(WHOLE | DEMO | http_links, edit=["crates/ritsu-demo/src/server.rs"])
        self.check(WHOLE | STRESS, edit=["crates/ritsu-stress/tests/runtime.rs"])
        # The in-memory transport is shared by tests and fuzz targets.
        for name in ("mod", "client"):
            self.check(WHOLE | {"fuzz", "miri-io"}, edit=[f"crates/ritsu-http/tests/common/{name}.rs"])
        self.check(WHOLE | {"fuzz", "miri-io", "windows"}, edit=["fuzz/corpus/compat_budget/closed"])
        # A proof and a benchmark include this file.
        self.check(http | VERIFIED | DEBUG_HTTP | {"comparison", "autobahn", "miri-io", "kani"}, edit=["crates/ritsu-http-proto/src/framing.rs"])
        self.check(http | http_links | {"autobahn"}, edit=["crates/ritsu-ws/src/session.rs"])
        tls = WHOLE | STRESS | DEMO | {"duplex", "fuzz", "windows"}
        # The TLS link checks read wire.rs and loan.rs as well as the proof bodies.
        links = {"library-proofs", "runtime-proofs", "io-controls"}
        self.check(tls | links, edit=["crates/ritsu-tls/src/wire.rs"])
        self.check(tls | VERIFIED, edit=["crates/ritsu-tls/src/stream/steps.rs"])
        self.check(tls | links | {"models", "weak-loom"}, edit=["crates/ritsu-tls/src/stream/loan.rs"])

    def test_runtime(self):
        self.check(RITSU | VERIFIED | COMPILED, edit=["crates/ritsu/src/runtime/vacancy.rs"])
        # Cargo does not compile the tests of a package for those that depend on it.
        for path in ("crates/ritsu/tests/spawn.rs", "crates/ritsu/examples/soak.rs"):
            self.check(RITSU - DEMO - {"fuzz", "miri-proto", "comparison", "counts", "stress-thread", "stress-worker"}, edit=[path])
        # The moved task body serves both the public runtime and the prototype checks.
        self.check(RITSU | VERIFIED | COMPILED | {"kani"}, edit=["crates/ritsu/src/core/task.rs"])
        self.check(WHOLE | {"windows", "miri-proto", "weak-loom"}, edit=["crates/ritsu-core-proto/tests/threads.rs"])
        self.check(RITSU | VERIFIED | {"miri-memory", "genmc", "weak-loom", "kani"}, edit=["crates/verus-memory/src/storage.rs"])
        self.check(RITSU | VERIFIED | COMPILED, add=["crates/ritsu/src/new.rs"])
        self.check(RITSU | VERIFIED | COMPILED, remove=["crates/ritsu/src/coop.rs"])

    def test_compiled_memory_inputs(self):
        for path in ("docs/atomic-accesses.md", "scripts/checkers/atomics.py", "scripts/checkers/herd.py"):
            self.check({"atomic-cuts", "genmc"}, edit=[path])
        self.check({"atomic-cuts"}, edit=["scripts/checkers/install-herd.sh"])
        for path in ("scripts/checkers/genmc.rs", ".github/actions/genmc/action.yml"):
            self.check({"genmc"}, edit=[path])
        # The atomic-cut tests now import the GenMC extractor.
        self.check({"atomic-cuts", "genmc"}, edit=["scripts/checkers/genmc_sites.py"])
        self.check({"models", "weak-loom"}, edit=["crates/ritsu/loom/tests/native_sync.rs"])
        self.check(ALL - WATCHING, edit=["crates/ritsu/loom/Cargo.lock"])
        self.check(NONE, edit=[".github/workflows/genmc.yml", ".github/workflows/weak-memory.yml"])

    def test_kani_selects_transitive_inputs_and_is_in_full(self):
        source = select['Tree'](FILES, lambda path: (select['ROOT'] / path).read_text(errors='replace'))
        covered = source.inputs('kani')
        for path in ('crates/ritsu-http-proto/src/h2/hpack/bits.rs', 'crates/ritsu-ws/src/frame/mask.rs',
                     'crates/ritsu/src/core/task/cell.rs', 'scripts/kani_checks.py'):
            self.assertIn(path, covered)
        self.assertNotIn('crates/ritsu-ws/src/session.rs', covered)
        self.assertEqual([j['needs'] for j in select['pack'](SUITES, True) if j['suites'] == 'kani'], ['kani'])

    def test_proofs(self):
        # packages.sh packs the proofs too.
        self.check(VERIFIED | {"stable"}, edit=["crates/ritsu/proofs/vacancy.rs"])
        self.check(VERIFIED | {"stable"}, edit=["crates/verus-memory/irc11/queue.rs"])
        self.check(VERIFIED | {"stable"}, add=["crates/verus-async/temporal/new.rs"])
        self.check({"models", "weak-loom"}, edit=["crates/ritsu/loom/tests/drain.rs"])
        # The proof runner follows the modules of the sources that scripts read.
        source = select['Tree'](FILES, lambda path: (select['ROOT'] / path).read_text(errors='replace'))
        self.assertIn("crates/ritsu/src/core/task/kani_pin.rs", source.inputs("library-proofs"))

    def test_queue_choice_fixture(self):
        self.check({"stable", "macos"}, edit=["perf/queue_choice.csv"])

    def test_counts_propagates_formatter_failure(self):
        source = select['Tree'](FILES, lambda path: (select['ROOT'] / path).read_text(errors='replace'))
        # Exercise the suite body without building or measuring anything.
        stubs = '''set -euo pipefail
        cargo() { :; }
        gofmt() { return 17; }
        go() { :; }
        python3() { :; }
        '''
        result = subprocess.run(['bash', '-c', stubs + source.commands('counts')], cwd=select['ROOT'])
        self.assertEqual(result.returncode, 17)

    def test_measurements(self):
        self.check({"comparison", "features", "macos"}, edit=["perf/src/bin/network.rs"])
        self.check({"comparison", "features", "macos", "worker-tcp"}, edit=["perf/src/bin/worker_tcp.rs"])
        self.check({"counts"}, edit=["perf/baseline/src/bin/bench.rs"])
        self.check({"counts"}, edit=["perf/baseline/limits.csv"])
        self.check({"counts"}, edit=["perf/multicore/measure.py"])

    def test_scripts(self):
        self.check({"liveness"}, edit=["scripts/temporal.sh"])
        for link in ("core-service-links", "retire-join-links"):
            self.check({"liveness"}, edit=[f"scripts/{link}.py"])
        self.check({"storage-controls", "stable"} | WEAK, edit=["crates/verus-memory/check-controls.sh"])
        self.check({"runtime-proofs", "library-proofs", "storage-controls", "stable"} | WEAK, edit=["crates/verus-memory/check-arena.py"])
        self.check({"uring"}, edit=["scripts/soak-report.py"])
        # Three suites start the proof runner, and one tests it.
        self.check({"runtime-proofs", "library-proofs", "io-controls", "stable"}, edit=["scripts/run-proofs.py"])
        self.check({"runtime-proofs", "library-proofs"}, edit=["scripts/vacancy-proof.py"])
        self.check({"runtime-proofs", "library-proofs", "io-controls"}, edit=["scripts/tls-links.py"])
        self.check({"runtime-proofs", "library-proofs"}, edit=["scripts/http-links.py"])
        controls = runpy.run_path(str(SCRIPT.with_name('run-proofs.py')))['SUITES']['io-controls']
        source = select['Tree'](FILES, lambda path: (select['ROOT'] / path).read_text(errors='replace'))
        self.assertCountEqual(controls, re.findall(r'scripts/[\w-]+-control.sh', source.commands('io-controls')))
        for path in controls:
            self.check({'io-controls'}, edit=[path])
        # A script that a control starts now, although it did not before.
        temporal = (select['ROOT'] / 'scripts/temporal.sh').read_text()
        self.check({"liveness"}, edit=["scripts/temporal.sh"], add=["scripts/brand-new.py"],
                   texts={"scripts/temporal.sh": temporal + "\npython3 scripts/brand-new.py\n"})
        self.check({"stable"}, edit=["scripts/tcb.py"])
        # The artifact corpus always runs in quick, not in a cached workspace build.
        self.check(NONE, edit=["scripts/test-ir-debug.py"])
        self.check(WEAK, edit=["scripts/weak-parallel.sh"])
        self.check(WEAK | {"atomic-cuts", "models", "genmc"}, edit=["scripts/memory.sh"])
        self.check({"fuzz"}, edit=["scripts/fuzz.sh"])
        self.check(DEMO, edit=["scripts/demo.sh"])
        self.check({"deny"}, edit=["scripts/deny.sh"])
        self.check(NONE, edit=[".github/workflows/fuzz.yml", ".github/workflows/macos.yml", ".github/workflows/native-soak.yml"])

    def test_parts_of_check(self):
        """A change of check.sh selects the suites whose part changed."""
        text = (select["ROOT"] / "scripts/check.sh").read_text()
        self.check({"uring"}, edit=["scripts/check.sh"], texts={"scripts/check.sh": text.replace("RITSU_SOAK_SECONDS=160", "RITSU_SOAK_SECONDS=1")})
        self.check({"runtime-proofs", "library-proofs"}, edit=["scripts/check.sh"], texts={"scripts/check.sh": text.replace("roots=()", "roots=(x)")})
        self.check(ALL, edit=["scripts/check.sh"], texts={"scripts/check.sh": text.replace("set -euo pipefail", "set -eu")})

    def test_everything_that_selects_all(self):
        for path in (".github/workflows/ci.yml", "scripts/ci-select.py", "scripts/ci-run.py", "scripts/bootstrap.sh",
                     "scripts/cached-verus.py", "scripts/proof_inputs.py", "Cargo.lock", "Cargo.toml", "perf/Cargo.lock",
                     ".github/workflows/suites.yml", "deny.toml", ".gitignore"):
            extra = {"kani"} if path in ("scripts/bootstrap.sh", "scripts/proof_inputs.py") else set()
            self.check((ALL - WATCHING) | extra, edit=[path])
        self.check(ALL - WATCHING, edit=["fuzz/Cargo.lock"])
        # Cargo reads the manifests of all members before it builds any.
        members = MIRI | {"uring", "weak-loom", "windows"}
        self.check(RITSU | members | {"deny", "ohm"}, edit=["crates/ritsu/Cargo.toml"])
        self.check(WHOLE | STRESS | DEMO | members | {"counts", "fuzz", "deny", "ohm"}, edit=["crates/ritsu-http/Cargo.toml"])
        self.check(ALL - WATCHING, add=["rust-toolchain.toml"])
        self.check(ALL - WATCHING, add=["something.unknown"])
        self.check(ALL - WATCHING, add=["crates/ritsu/build.bin"])
        self.check(ALL - WATCHING, add=["scripts/nobody-starts-this.py"])

    def test_compilers(self):
        later = keys(FILES, {}, ("later", "nightly"))
        self.assertTrue(all(later[s] != BEFORE[s] for s in SUITES))
        later = keys(FILES, {}, ("stable", "later"))
        self.assertEqual({s for s in SUITES if later[s] != BEFORE[s]}, NIGHTLY)


class Reports(unittest.TestCase):
    def test_since_when(self):
        # c8 was cancelled, and selection skipped the suite at c6.
        commits = [f"c{n}" for n in range(9, 0, -1)]
        outcome = {"c9": False, "c7": False, "c5": False, "c4": True, "c3": False}
        results = {c: [{"a": (ok, "k")}] for c, ok in outcome.items()}
        self.assertEqual(select["since"]("a", commits, results), ("c4", "c5"))
        self.assertEqual(select["since"]("a", commits[:3], results), (None, "c7"))
        self.assertEqual(select["since"]("b", commits, results), (None, None))

    def test_macos(self):
        def record(commit, ok, value):
            return {"commit": commit, "time": "2026-12-27T10:00:00Z", "results": {"macos": (ok, value)}}
        state = select["macos_state"]
        self.assertEqual(state("k2", [record("b", True, "k2"), record("a", False, "k1")]), ("macOS passed with these files.", True))
        text, fine = state("k3", [record("b", False, "k2"), record("a", True, "k1")])
        self.assertFalse(fine)
        self.assertIn("has not passed", text)
        self.assertIn("The last pass was a at 2026-12-27T10:00", text)
        self.assertIn("macOS fails", state("k2", [record("b", False, "k2")])[0])
        self.assertFalse(state("k", [])[1])

    def test_daily(self):
        def run(name, conclusion, at, branch="main"):
            return {"name": name, "conclusion": conclusion, "created_at": at, "head_branch": branch}
        runs = [run("Fuzzing", "failure", "1"), run("Fuzzing", "success", "2"), run("Deep checks", "failure", "3"),
                run("Deep checks", "cancelled", "4"), run("Checks", "failure", "5", "other"), run("Unknown", "failure", "6")]
        self.assertEqual([r["name"] for r in select["failed_daily"](runs)], ["Deep checks"])
        # The pass of the day before says nothing about a day without a verdict.
        runs = [run("Deep checks", "success", "1"), run("Deep checks", "cancelled", "2")]
        self.assertEqual([r["created_at"] for r in select["failed_daily"](runs)], ["2"])

    def test_a_week_covers_every_mutation_of_each_area_once(self):
        workflow = (select["ROOT"] / ".github/workflows/deep-checks.yml").read_text()
        areas = {}
        for area, slice_, slices in re.findall(r"- area: (\w+)\n(?: +slice: (\d+)\n +slices: (\d+)\n)?", workflow):
            areas.setdefault(area, []).append((int(slice_ or 0), int(slices or 1)))
        self.assertEqual(len(areas), 5)
        for area, jobs in areas.items():
            parts = sorted((day * slices + slice_, 7 * slices) for day in range(7) for slice_, slices in jobs)
            self.assertEqual(parts, [(n, 7 * len(jobs)) for n in range(7 * len(jobs))], area)

    def test_daily_workflows_exist(self):
        names = {}
        for path in (select["ROOT"] / ".github/workflows").glob("*.yml"):
            text = path.read_text()
            names[re.search(r"(?m)^name: (.*)$", text)[1]] = "  schedule:" in text
        self.assertEqual({n for n, daily in names.items() if daily}, set(select["DAILY"]))

    def test_audit(self):
        read = lambda path: (select["ROOT"] / path).read_text(errors="replace")
        source, root = select["Tree"](FILES, read, WORDS), select["ROOT"]
        log = f"""1 openat(AT_FDCWD, "a", O_RDONLY) = 3<{root}/crates/verus-memory/src/storage.rs>
2 openat(AT_FDCWD</x>, "b", O_RDONLY) = 4<{root}/crates/ritsu/src/../src/coop.rs>
3 openat(AT_FDCWD</x>, "c", O_RDONLY) = 5</usr/lib/c.so>
"""
        self.assertEqual(select["audit"](source, "miri-memory", log), (["crates/ritsu/src/coop.rs"], 2))
        self.assertEqual(select["audit"](source, "stable", log), ([], 2))


class Records(unittest.TestCase):
    RESULTS = {"stable": (True, "0123456789ab"), "miri-io": (False, "ba9876543210")}

    def test_name(self):
        name = select["record_name"]("c" * 64, "7-1-stable", self.RESULTS)
        self.assertEqual(select["parse_record"](name), {"commit": "c" * 12, "results": self.RESULTS})
        self.assertIsNone(select["parse_record"]("passed-stable-0123"))
        # Even a job with every suite fits into a name of GitHub.
        for job in select["pack"]([s for s in SUITES if select["SUITES"][s]["group"] != "quick"], True):
            select["record_name"]("c" * 64, "9" * 12 + "-10-" + job["suites"].split()[0],
                                  {s: (False, "0" * 12) for s in job["suites"].split()})

    def answer(self, caches, wanted):
        environment = {"GITHUB_REPOSITORY": "o/r", "GITHUB_TOKEN": "t", "GITHUB_REF": "refs/pull/1/merge"}
        body = io.BytesIO(json.dumps({"actions_caches": caches}).encode())
        with mock.patch.dict(os.environ, environment), mock.patch("urllib.request.urlopen", return_value=body):
            return select["known_passes"](wanted)

    def test_whose_pass_counts(self):
        name = select["record_name"]("c" * 64, "7-1-stable", self.RESULTS)
        wanted = {"stable": "0123456789ab", "miri-io": "ba9876543210", "uring": "0123456789ab"}
        for ref, known in (("refs/heads/main", {"stable"}), ("refs/pull/1/merge", {"stable"}),
                           ("refs/pull/2/merge", set()), ("refs/heads/ci-trial", set())):
            self.assertEqual(self.answer([{"key": name, "ref": ref, "created_at": "1"}], wanted), known, ref)
        self.assertEqual(self.answer([{"key": name, "ref": "refs/heads/main", "created_at": "1"}], {"stable": "another"}), set())
        self.assertEqual(self.answer([], wanted), set())

    def test_newer_failure_supersedes_same_input_pass(self):
        rows = [{'commit': at, 'time': at, 'results': {'macos': (ok, 'k')}}
                for at, ok in [('2', False), ('1', True)]]
        self.assertEqual(select['passed'](rows), set())
        self.assertFalse(select['macos_state']('k', rows)[1])
        self.assertEqual(select['passed'](rows[::-1]), {('macos', 'k')})
        self.assertTrue(select['macos_state']('k', rows[::-1])[1])

    def test_only_trusted_full_dispatch_can_cover_a_landing(self):
        wanted = {"stable": "compiler-one"}
        push = {"GITHUB_REPOSITORY": "o/r", "GITHUB_REF": "refs/heads/main", "GITHUB_SHA": "a" * 40,
                "GITHUB_EVENT_NAME": "push"}
        run = {"id": 42, "head_sha": push["GITHUB_SHA"], "head_repository": {"full_name": "o/r"},
               "event": "workflow_dispatch", "path": ".github/workflows/ci.yml", "conclusion": "success"}
        job = {"name": select["full_label"](wanted), "conclusion": "success"}

        def accepted(change=None, marker=None, event="push"):
            replies = [{"workflow_runs": [run | (change or {})]}, {"jobs": [job | (marker or {})]}]
            with mock.patch.dict(os.environ, push | {"GITHUB_EVENT_NAME": event}), mock.patch("sys.stdout", io.StringIO()), \
                    mock.patch.dict(select["landed"].__globals__, ask=mock.Mock(side_effect=replies)):
                return select["landed"](wanted)

        self.assertTrue(accepted())
        self.assertFalse(accepted(event="pull_request"))
        for change in ({"head_repository": {"full_name": "fork/r"}}, {"event": "pull_request"},
                       {"head_sha": "b" * 40}, {"path": "other.yml"}, {"conclusion": "failure"}):
            self.assertFalse(accepted(change), change)
        for marker in ({"name": "quick"}, {"conclusion": "skipped"},
                       {"name": select["full_label"]({"stable": "compiler-two"})}):
            self.assertFalse(accepted(marker=marker), marker)

    def test_no_answer_means_run(self):
        environment = {"GITHUB_REPOSITORY": "o/r", "GITHUB_TOKEN": "t"}
        with mock.patch.dict(os.environ, environment), \
                mock.patch("urllib.request.urlopen", side_effect=OSError), mock.patch("sys.stderr", io.StringIO()):
            self.assertEqual(select["known_passes"]({"stable": "k"}), set())


    def test_no_compiler_date(self):
        answers = [OSError("slow"), io.BytesIO(b"2026-12-24\n"), OSError(), OSError(), OSError()]
        with mock.patch("urllib.request.urlopen", side_effect=answers), mock.patch("sys.stderr", io.StringIO()):
            dates = select["toolchains"](pause=0)
        self.assertEqual(dates["stable"], "2026-12-24")
        self.assertTrue(dates["nightly"].startswith("unknown at"))


class Jobs(unittest.TestCase):
    def test_api_comparison(self):
        changed = select["api_changed"]
        for crate in ("ritsu", "ritsu-http-proto", "ritsu-http", "ritsu-tls", "ritsu-ws", "ritsu-compat"):
            self.assertTrue(changed([f"crates/{crate}/src/lib.rs"]), crate)
        self.assertTrue(changed(["docs/ci.md", "Cargo.lock"]))
        self.assertTrue(changed(["scripts/api-diff.py"]))
        self.assertFalse(changed(["docs/ci.md", "crates/ritsu-demo/src/main.rs"]))
        workflow = (select["ROOT"] / ".github/workflows/ci.yml").read_text()
        job = workflow.split("\n  api:\n")[1].split("\n  quick:")[0]
        self.assertIn("needs.first.outputs.api == 'true'", job)
        self.assertIn("continue-on-error: true", job)
        self.assertIn("GITHUB_STEP_SUMMARY", job)

    def test_every_suite_once(self):
        linux = [s for s in SUITES if select["SUITES"][s]["group"] not in ("quick", "windows", "macos")]
        for full in (False, True):
            jobs = select["pack"](linux, full)
            self.assertEqual(sorted(s for j in jobs for s in j["suites"].split()), sorted(linux))
            # Suites that share builds or stored answers stay together.
            for job in jobs:
                for group in {select["SUITES"][s]["group"] for s in job["suites"].split()}:
                    members = {s for s in linux if select["SUITES"][s]["group"] == group}
                    if group == "compiled-memory":
                        self.assertIn(job["suites"], COMPILED)
                        self.assertEqual(job["needs"], group)
                        continue
                    if group == "miri":
                        members -= {"miri-proto"}
                        if "miri-proto" in job["suites"].split():
                            self.assertEqual((job["suites"], job["needs"]), ("miri-proto", "miri"))
                            continue
                    if full and group == 'proofs':
                        members -= {'io-controls'}
                        if 'io-controls' in job['suites'].split():
                            self.assertEqual(job['suites'], 'io-controls')
                            continue
                    if full and group == "demo":
                        self.assertEqual(len(members.intersection(job["suites"].split())), 1)
                    else:
                        self.assertLessEqual(members, set(job["suites"].split()))
        self.assertEqual(select["pack"]([]), [])

    def test_counts_is_alone_and_long_checks_start_first(self):
        for full in (False, True):
            for subset in (["counts", "autobahn"], ["features", "counts"], ["counts", "comparison", "ohm"]):
                jobs = select["pack"](subset, full)
                self.assertEqual([j["suites"] for j in jobs if "go" in j["needs"]], ["counts"])
        controls, proofs = select["pack"](sorted(VERIFIED), True)
        self.assertEqual((controls['suites'], controls['needs']), ('io-controls', 'verus'))
        self.assertEqual(proofs['suites'].split()[0], 'liveness')
        self.assertLessEqual(proofs["minutes"], select["FULL_MINUTES"])

    def test_needs(self):
        job, = select["pack"](["weak-even"])
        self.assertEqual((job["suites"], job["needs"]), ("weak-even", "verus weak"))


class Coverage(unittest.TestCase):
    def test_every_suite_exists(self):
        text = (select["ROOT"] / "scripts/check.sh").read_text()
        for suite in SUITES:
            self.assertRegex(text, rf"(?m)^  (?:[\w-]+\|)*{suite}(?:\|[\w-]+)*\)$")

    def test_scripts_of_rules_exist(self):
        for suite, rule in select["SUITES"].items():
            for path in rule.get("scripts", []):
                self.assertIn(path, FILES, suite)

    def test_older_commits_need_not_have_them(self):
        files = {path: entry for path, entry in FILES.items() if path != "perf/multicore/spread.py"}
        older = select["Tree"](files, lambda path: (select["ROOT"] / path).read_text(errors="replace"))
        self.assertNotIn("perf/multicore/spread.py", older.inputs("counts"))

    def test_comparison_before_a_suite_was_added(self):
        def read(path):
            text = (select["ROOT"] / path).read_text(errors="replace")
            return text.replace("  miri-proto)", "  older-name)") if path == select["CHECK"] else text

        older = select["Tree"](FILES, read, historical=True)
        self.assertEqual(older.commands("miri-proto"), "")
        self.assertNotEqual(older.commands("stable"), "")
        with self.assertRaisesRegex(ValueError, "miri-proto"):
            select["Tree"](FILES, read)

    def test_helpers_by_hand(self):
        """No suite and no workflow may start a helper that the selection ignores."""
        texts = [select["ROOT"] / "scripts/check.sh", *(select["ROOT"] / ".github/workflows").glob("*.yml")]
        others = [p for p in (select["ROOT"] / "scripts").glob("*.*") if p.suffix in (".py", ".sh") and p.name not in ("ci-select.py", "test-ci-select.py")]
        for path in select["BY_HAND"]:
            self.assertIn(path, FILES)
            name = path.split("/")[-1]
            for file in {*texts, *others} - {select["ROOT"] / path}:
                self.assertNotIn(name, file.read_text(errors="replace"), file)

    def test_suites_are_only_called(self):
        """Only ci.yml may start the long part, so that the runs of main take turns."""
        text = (select["ROOT"] / ".github/workflows/suites.yml").read_text()
        self.assertEqual(re.findall(r"(?ms)^on:\n  (\w+):", text), ["workflow_call"])
        callers = [p.name for p in (select["ROOT"] / ".github/workflows").glob("*.yml") if "workflows/suites.yml" in p.read_text()]
        self.assertEqual(callers, ["ci.yml"])

    def test_macos_starts_for_its_code(self):
        text = (select["ROOT"] / ".github/workflows/macos.yml").read_text()
        patterns = re.findall(r"(?m)^      - '([^']+)'$", text)
        starts = [re.compile(re.escape(p).replace(r"\*\*", ".*").replace(r"\*", "[^/]*") + "$") for p in patterns]
        for pattern, start in zip(patterns, starts):
            self.assertTrue("**" in pattern or any(start.match(p) for p in FILES), f"{pattern} matches no file")
        for path in FILES:
            if path.startswith("crates/") and path.endswith(".rs") and "/loom/" not in path:
                code = re.sub(r"(?m)^\s*//.*$", "", (select["ROOT"] / path).read_text(errors="replace"))
                if 'target_os = "macos"' in code or "kqueue" in path:
                    self.assertTrue(any(s.match(path) for s in starts), f"{path} is missing in macos.yml")
                # A condition for a whole file also holds for the code that it includes.
                if any(s.match(path) for s in starts) and re.search(r'(?m)^#!\[cfg\(.*("macos"|\bunix\b)', code):
                    for name in re.findall(r'(?:include!\(|#\[path = )"([^"]+\.rs)"', code):
                        part = os.path.normpath(os.path.join(os.path.dirname(path), name))
                        if part in FILES:
                            self.assertTrue(any(s.match(part) for s in starts), f"{part} is missing in macos.yml, {path} includes it")

    def test_measurement_pipelines_propagate_errors(self):
        # Actions enables pipefail only when bash is requested explicitly.
        for name in ('baseline', 'defaults', 'prototype', 'receive', 'multicore'):
            workflow = (select['ROOT'] / f'.github/workflows/{name}.yml').read_text()
            marker = 'cat spread/rehearsal/' if name == 'multicore' else 'tee results/environment.txt'
            steps = [step for step in workflow.split('\n      - ') if marker in step]
            self.assertEqual(len(steps), 2 if name == 'prototype' else 1, name)
            for step in steps:
                self.assertIn('shell: bash', step, name)

    def test_quota_setup_checks_runner_access(self):
        workflow = (select['ROOT'] / '.github/workflows/prototype.yml').read_text()
        step = next(s for s in workflow.split('\n      - ') if 'sudo mktemp -d "$root/ritsu-swap.XXXXXX"' in s)
        self.assertIn('shell: bash', step)
        self.assertIn('grep -qw cpu "$root/cgroup.controllers"', step)
        self.assertIn('sudo tee "$root/cgroup.subtree_control"', step)
        self.assertIn('sudo chmod 755 "$group"', step)
        self.assertIn('for name in cpu.max cpu.stat cgroup.procs', step)
        self.assertIn('[[ ! -r "$group/$name" ]]', step)
        self.assertIn("grep -q '^nr_throttled ' ", step)

    def test_connection_census_dispatch(self):
        workflow = (select['ROOT'] / '.github/workflows/prototype.yml').read_text()
        job = workflow.split('\n  protocols:\n')[1].split('\n  protocol-report:')[0]
        self.assertIn('options: [protocol, protocol-controls, protocol-headroom, protocol-headroom-one, '
                      'protocol-headroom-eight, protocol-headroom-tail, memory, overload, smoke, calibrate, calibrate-split, calibrate-repair, protocol-stage2]\n        default: protocol', workflow)
        self.assertIn('calibration+=(--controls)', job)
        self.assertIn('protocol-headroom*) calibration+=(--controls --headroom)', job)
        self.assertIn('--only "$PROTOCOL_ONLY"', job)
        self.assertIn("inputs.protocol_work == 'protocol-stage2' && 'ubuntu-24.04-arm'", job)
        self.assertIn('python3 perf/protocells.py "${args[@]}" --stage2-paced', job)
        calibration = workflow.split('\n  protocol-calibration:\n')[1].split('\n  protocols:')[0]
        self.assertIn('runner: [ubuntu-24.04, ubuntu-24.04-arm]\n        host: [1, 2, 3, 4]', calibration)
        self.assertIn('inputs.protocol_candidate !=', calibration)
        self.assertIn('loads=(moderate)', calibration)
        self.assertIn('if [[ $RUNNER_ARCH == ARM64 ]]; then loads+=(capacity); fi', calibration)
        self.assertIn('if [[ $PROTOCOL_WORK == calibrate-repair ]]; then extra+=(--repair); fi', calibration)
        self.assertIn('perf/protocells.py --controls --calibration-load "$load" "${extra[@]}"', calibration)
        self.assertNotRegex(calibration, r'vars\.|ubicloud|--candidate')
        self.assertIn('timeout-minutes: 55', job)
        self.assertIn("inputs.protocol_work == 'memory' && '[2,8]'", job)
        self.assertIn('memory|overload)', job)
        self.assertIn('perf/gatecensus.py "$PROTOCOL_WORK"', job)
        self.assertIn('--workers "$WIDTH" --out results', job)
        self.assertIn('smoke) python3 perf/protocells.py --smoke', job)
        self.assertIn('^([0-9a-f]{40}|[0-9a-f]{64})$', job)
        self.assertIn('git rev-parse --verify --end-of-options "$CANDIDATE^{commit}"', job)
        self.assertIn('results/preflight.log', job)
        self.assertIn('if: always()', job)
        self.assertIn('path: host-${{ matrix.host }}/results', job)

    def test_checks_counts_uses_short_runner_except_in_audit_hosted_and_forks(self):
        workflows = select["ROOT"] / ".github/workflows"
        suites = (workflows / "suites.yml").read_text()
        self.assertIn("runs-on: ${{ (inputs.hosted || inputs.audit || github.event.pull_request.head.repo.fork) && 'ubuntu-24.04' "
                      "|| matrix.suites == 'counts' && (vars.SHORT_RUNNER || 'ubuntu-24.04') ||", suites)
        for name in ('ci', 'suites', 'workflow-lint'):
            text = (workflows / f'{name}.yml').read_text()
            for line in re.findall(r'(?m)^    runs-on:.*vars\..*$', text):
                if 'matrix.prover' not in line:  # Only a schedule or manual dispatch can start it.
                    self.assertIn('github.event.pull_request.head.repo.fork', line, name)
                if name != 'workflow-lint':
                    self.assertIn('inputs.audit', line, name)
                    self.assertIn('inputs.hosted', line, name)
        prototype = (workflows / "prototype.yml").read_text()
        self.assertRegex(prototype, r"(?m)^  counts:\n    # Includes timings[^\n]*\n    if: inputs.checks && inputs.arm_mode != 'pilot'\n    runs-on: ubuntu-24.04$")
        self.assertEqual(set(select["AUDITED"]), VERIFIED | MIRI | {"stable", "features", "comparison", "uring", "kani"})

    def test_paid_runners(self):
        """Only multicore.yml names the largest runners, only a person can start it, and it cannot run for long.

        Paid ARM qualification needs the combined plan; the other workflows still use free hosted qualifying runners."""
        root = select["ROOT"]
        paid = [p.name for p in (root / ".github").rglob("*") if p.is_file() and "ubicloud-standard-30" in p.read_text(errors="replace").lower()]
        self.assertEqual(paid, ["multicore.yml"])
        for name in ('baseline', 'dissect', 'http1-cost', 'http2-cost', 'multicore', 'prototype', 'websocket-cost'):
            workflow = (root / f'.github/workflows/{name}.yml').read_text()
            modes = 'qualifying, pilot, paid-qualifying' if name == 'multicore' else 'qualifying, pilot'
            self.assertIn(f'options: [{modes}]\n        default: qualifying', workflow)
            self.assertIn('perf/arm-host.py', workflow)
            if name not in ('dissect', 'multicore'):
                self.assertRegex(workflow, r'perf/arm-host\.py review[^\n]+--pilot')
        for name in ("prototype", "dissect"):
            workflow = (root / f".github/workflows/{name}.yml").read_text()
            extra_choice = ", github-arm64" if name == 'prototype' else ""
            self.assertIn(f"type: choice\n        options: [ubuntu-24.04, ubuntu-24.04-arm{extra_choice}]", workflow)
            if name == 'prototype':
                timed = workflow.split('\n  measure:\n')[1].split('\n  protocols:')[0]
                self.assertIn("(inputs.runner == 'github-arm64' || inputs.runner == 'ubuntu-24.04-arm') && 'ubuntu-24.04-arm' || 'ubuntu-24.04'", timed)
                untimed = "inputs.protocol_work == 'smoke'"
            else:
                untimed = "inputs.group == 'instructions'"
            # Dispatch input is compared to fixed names, never used as a runner label.
            for line in re.findall(r"(?m)^ +runs-on: (.*inputs.*)$", workflow):
                self.assertNotRegex(line, r"(?:\|\||&&|\$\{\{)\s*inputs\.runner\s*(?:\|\||&&|\}\})")
                if 'vars.ARM_RUNNER' in line:
                    self.assertIn(f"{untimed} && vars.ARM_RUNNER", line)
                    self.assertIn(f"{untimed} && vars.SHORT_RUNNER", line)
        text = (root / ".github/workflows/multicore.yml").read_text()
        code = re.sub(r"(?m)^\s*#.*\n|\s#.*$", "", text)
        top = dict(re.findall(r"(?m)^(\w+):(.*(?:\n .*)*)", code))
        self.assertEqual(re.findall(r"(?m)^  ([\w-]+):", top["on"]), ["workflow_dispatch"])
        self.assertEqual(top["permissions"].split(), ["contents:", "read"])
        self.assertEqual(code.count("permissions:"), 2)
        plan, paid_job = code.split('\n  plan:', 1)[1].split('\n  qualify:')
        self.assertNotRegex(code, r'\bsecrets\b')
        self.assertEqual(code.count('github.token'), 1)
        self.assertIn('actions: read', plan)
        self.assertIn('qualification.py approve', plan)
        self.assertIn('needs: plan', paid_job)
        self.assertIn('needs.plan.outputs.approval', paid_job)
        self.assertIn('github.run_attempt == 1', paid_job)
        self.assertIn('fromJSON(needs.plan.outputs.matrix)', paid_job)
        self.assertIn('timeout-minutes: ${{ matrix.minutes }}', paid_job)
        self.assertIn("group: multicore", top["concurrency"])
        limits = re.findall(r"(?m)^    timeout-minutes: (.*)$", code)
        self.assertEqual(len(limits), code.count("runs-on:"))
        self.assertEqual(limits.count('${{ matrix.minutes }}'), 1)
        self.assertTrue(all(limit.isdigit() and int(limit) <= 60 for limit in limits if limit != '${{ matrix.minutes }}'), limits)

    def test_paid_sample_cannot_qualify(self):
        review = runpy.run_path(str(select['ROOT'] / 'perf/arm-host.py'))['report']
        with tempfile.TemporaryDirectory() as directory, mock.patch('sys.stdout', new=io.StringIO()):
            folder = Path(directory)
            (folder / 'samples.csv').touch()
            with self.assertRaises(FileNotFoundError):
                review(folder, ['samples.csv'], False)
            record = folder / 'runner.json'
            record.write_text(json.dumps(dict(arch='aarch64', environment='self-hosted', seconds=20)))
            with self.assertRaisesRegex(SystemExit, 'cannot qualify'):
                review(folder, ['samples.csv'], False)
            review(folder, ['samples.csv'], True)
            record.write_text(json.dumps(dict(arch='aarch64', environment='github-hosted', seconds=20)))
            review(folder, ['samples.csv'], False)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--changed"]:
        revision = sys.argv[2]
        changed = runpy.run_path(str(SCRIPT.with_name("run-proofs.py")))["changed"]
        files = changed(select["ROOT"], "" if revision.startswith("-") else revision)
        if not any(p.startswith(".github/") or p in ("scripts/ci-select.py", "scripts/test-ci-select.py")
                   or (Path(p).is_file() and 'target_os = "macos"' in Path(p).read_text(errors="replace"))
                   for p in files):
            sys.exit(0)
        del sys.argv[1:]
    unittest.main()
