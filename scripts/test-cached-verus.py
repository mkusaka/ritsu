"""Check when a stored answer of the verifier is used, with a fake verifier."""
from concurrent.futures import ThreadPoolExecutor
import os
import runpy
import threading
from unittest.mock import patch
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

# A complete run of CI sets such variables, and the tests choose their own.
for name in [n for n in os.environ if n.startswith(("RITSU_", "VERUS", "IRC11_"))]:
    del os.environ[name]
SCRIPTS = Path(__file__).resolve().parent
FAKE = """#!/usr/bin/env python3
import os, pathlib, sys
here, args = pathlib.Path(__file__).parent, sys.argv[1:]
(here / "calls").open("a").write("x")
root = next(a for a in args if a.endswith(".rs"))
report = next(a for a in args if a.startswith("--emit=dep-info=")).split("=", 2)[2].split(",")[0]
extra = os.environ.get("FAKE_READS", "")
pathlib.Path(report).write_text(f"out: {root} {extra}\\n" + os.environ.get("FAKE_ENV", ""))
text = pathlib.Path(root).read_text()
if "--compile" in args:
    pathlib.Path(args[args.index("--export") + 1]).write_text("export")
    (pathlib.Path(args[args.index("--out-dir") + 1]) / "libx.rlib").write_text("library")
print("checked", root, os.environ.get("FAKE_SAYS", ""))
print("details in", os.path.abspath(root), file=sys.stderr)
sys.exit(int(os.environ.get("FAKE_EXIT", "bad" in text)))
"""


class Store(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        for name in ("scripts", "release", ".tools", "src"):
            (self.root / name).mkdir()
        for name in ("cached-verus.py", "proof_inputs.py"):
            shutil.copy(SCRIPTS / name, self.root / "scripts")
        (self.root / "release/verus").write_text(FAKE)
        (self.root / "release/verus").chmod(0o755)
        (self.root / "release/vstd.vir").write_text("library")
        (self.root / "src/step.rs").write_text("step")
        self.launcher = subprocess.run(
            [sys.executable, "scripts/cached-verus.py", "--install", str(self.root / "release/verus")],
            cwd=self.root, stdout=subprocess.PIPE, text=True, check=True).stdout.strip()

    def calls(self):
        path = self.root / "release/calls"
        return len(path.read_text()) if path.exists() else 0

    def control(self, text='include!("../../src/step.rs");', options=(), **environment):
        """Run the verifier on a fresh scratch copy, as a control script does."""
        with tempfile.TemporaryDirectory(dir=self.root / ".tools") as folder:
            path = Path(folder).relative_to(self.root) / "root.rs"
            (self.root / path).write_text(text)
            before = self.calls()
            result = subprocess.run([self.launcher, str(path), *options], cwd=self.root, text=True,
                                    env={**os.environ, **environment}, capture_output=True)
            self.assertIn(f"checked {path}", result.stdout)
            self.assertIn(f"details in {self.root / path}", result.stderr)
            return result.returncode, self.calls() - before

    def test_concurrent_install(self):
        install = runpy.run_path(str(self.root / 'scripts/cached-verus.py'))['install']
        replace = os.replace
        workers = 8
        published = threading.Barrier(workers, timeout=30)
        started = threading.Barrier(workers, timeout=30)

        def publish(source, destination):
            replace(source, destination)
            # Hold all installers immediately after rename, before any can chmod.
            published.wait()
            try:
                subprocess.run([self.launcher, 'src/step.rs'], cwd=self.root,
                               capture_output=True, check=True, timeout=30)
            finally:
                started.wait()

        with patch('os.replace', publish), ThreadPoolExecutor(workers) as pool:
            results = list(pool.map(install, [self.root / 'release/verus'] * workers))
        self.assertEqual(results, [self.launcher] * workers)

    def test_only_a_failed_obligation_is_a_rejection(self):
        limit = 'error: while loop: Resource limit (rlimit) exceeded; consider rerunning'
        failed = 'error: postcondition not satisfied'
        for index, (says, recorded) in enumerate((
            (limit + '\nerror: aborting due to 1 previous error', True),
            (limit + '\nnote: postcondition not satisfied', True),
            (failed + '\nthread panicked at x', True),
            (failed + '\n' + limit + '\nerror: aborting due to 2 previous errors', False),
            (failed, False),
        )):
            with self.subTest(says=says):
                errors = self.root / f'errors{index}'
                self.control('bad', FAKE_SAYS='\n' + says, RITSU_CONTROL_ERRORS=str(errors))
                self.assertEqual(errors.exists(), recorded)

    def test_same_input(self):
        self.assertEqual(self.control(), (0, 1))
        self.assertEqual(self.control(), (0, 0))

    def test_rejection(self):
        self.assertEqual(self.control("bad"), (1, 1))
        self.assertEqual(self.control("bad"), (1, 0))

    def test_changes(self):
        self.control()
        (self.root / "src/step.rs").write_text("another step")
        self.assertEqual(self.control(), (0, 1))
        self.assertEqual(self.control('include!("../../src/step.rs"); // mutated'), (0, 1))
        self.assertEqual(self.control(options=["--verify-root", "--verify-function", "f"]), (0, 1))
        self.assertEqual(self.control(options=["--cfg", "broken"]), (0, 1))
        for calls in (1, 0):
            self.assertEqual(self.control(options=["--triggers-mode", "silent"]), (0, calls))
        (self.root / "release/vstd.vir").write_text("another library")
        self.assertEqual(self.control(), (0, 1))
        self.assertEqual(self.control(), (0, 0))

    def test_rebuilt_verifier(self):
        self.control()
        (self.root / 'release/verus').write_text(FAKE + '# rebuilt\n')
        self.assertEqual(self.control(), (0, 1))

    def test_new_module(self):
        self.control("mod late;")
        self.assertEqual(self.control("mod late;"), (0, 0))
        # The scan looks where the module may appear.
        (self.root / "src/late.rs").write_text("")
        self.control('#[path = "../../src/late.rs"] mod late;')
        (self.root / "src/late.rs").write_text("changed")
        self.assertEqual(self.control('#[path = "../../src/late.rs"] mod late;'), (0, 1))

    def test_answers_that_are_not_stored(self):
        for environment in (
            {"FAKE_READS": "src/unseen.rs"},
            {"FAKE_ENV": "# env-dep:HOME=/x\n"},
            {"FAKE_EXIT": "101"},
            {"FAKE_SAYS": "Resource limit (rlimit) exceeded"},
        ):
            with self.subTest(environment=environment):
                self.assertEqual(self.control(**environment)[1], 1)
                self.assertEqual(self.control(**environment)[1], 1)
        self.assertFalse((self.root / ".tools/proof-cache").exists())

    def test_fresh(self):
        self.control()
        self.assertEqual(self.control(RITSU_PROOF_FRESH="1"), (0, 1))
        self.assertEqual(self.control(), (0, 0))

    def test_library(self):
        outputs = self.root / ".tools/out"
        outputs.mkdir()
        (self.root / "src/lib.rs").write_text("")
        command = [self.launcher, "--crate-type=lib", "--crate-name", "x", "--export", ".tools/out/x.vir",
                   "--compile", "--out-dir", ".tools/out", "src/lib.rs"]
        for calls in (1, 1):
            subprocess.run(command, cwd=self.root, check=True, capture_output=True)
            self.assertEqual(self.calls(), calls)
            self.assertEqual((outputs / "x.vir").read_text(), "export")
            self.assertEqual((outputs / "libx.rlib").read_text(), "library")
            shutil.rmtree(outputs)
            outputs.mkdir()

    def test_library_in_scratch(self):
        """A root of the repository can import a library that the script built in its scratch directory."""
        for calls in (1, 1):
            with tempfile.TemporaryDirectory(dir=self.root / ".tools") as folder:
                (Path(folder) / "x.rlib").write_text("library")
                subprocess.run([self.launcher, "--extern", f"x={folder}/x.rlib", "src/step.rs"], cwd=self.root,
                               check=True, capture_output=True)
            self.assertEqual(self.calls(), calls)

    def test_unknown_option(self):
        path = self.root / "src/step.rs"
        result = subprocess.run([self.launcher, str(path), "--emit=dep-info=x.d", "--unknown"], cwd=self.root, capture_output=True)
        self.assertEqual((result.returncode, self.calls()), (0, 1))
        self.assertFalse((self.root / ".tools/proof-cache").exists())

    def test_launcher_looks_like_a_release(self):
        folder = Path(self.launcher).parent
        self.assertEqual((folder / "vstd.vir").read_text(), "library")
        again = subprocess.run([sys.executable, "scripts/cached-verus.py", "--install", self.launcher],
                               cwd=self.root, stdout=subprocess.PIPE, text=True).stdout.strip()
        self.assertEqual(again, self.launcher)


if __name__ == "__main__":
    unittest.main()
