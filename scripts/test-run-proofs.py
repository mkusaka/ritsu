"""Check selection, reuse and failure reporting of the proof runner."""
import contextlib
import io
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import sys
import tempfile
import time
import unittest

from mutate import mutate

MODULE = runpy.run_path(str(Path(__file__).with_name("run-proofs.py")))
VERIFIER = """#!/bin/sh
for root; do :; done
echo "$root" >> runs
echo "Proof of $root"
echo "note: automatic trigger"
! grep -q BROKEN "$root"
"""


class Runner(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        for name, text in {
            "tools/verus": VERIFIER,
            "tools/version.json": "1",
            "tools/vstd.vir": "",
            "crates/a/src/lib.rs": "mod step;",
            "crates/a/src/step.rs": "",
            "crates/a/src/deep.rs": "",
            "crates/a/proofs/one.rs": 'include!("shared/model.rs");',
            "crates/a/proofs/two.rs": '#[path = "../src/lib.rs"] mod source;',
            "crates/a/proofs/shared/model.rs": 'macro_rules! m {() => {include! ( "../../src/deep.rs" );}}',
        }.items():
            self.write(name, text)
        (self.root / "tools/verus").chmod(0o755)
        self.checks = self.fresh()

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        # A result is stored only if its inputs are older than the run.
        os.utime(path, (time.time() - 10,) * 2)

    def fresh(self):
        return MODULE["Checks"](self.root, {"VERUS": str(self.root / "tools/verus"), "PATH": os.environ["PATH"]})

    def run_all(self):
        """Run every root and return the exit code, the output and what really ran."""
        checks, log = self.fresh(), self.root / "runs"
        log.unlink(missing_ok=True)
        raw = io.BytesIO()
        output = io.TextIOWrapper(raw, write_through=True)
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            code = MODULE["run"](checks, checks.roots(), 2)
        ran = sorted(Path(line).stem for line in log.read_text().split()) if log.exists() else []
        return code, raw.getvalue().decode(), ran

    def test_selection_is_transitive(self):
        select = MODULE["select"]
        one, two = "crates/a/proofs/one.rs", "crates/a/proofs/two.rs"
        self.assertEqual(self.checks.roots(), [one, two])
        self.assertEqual(select(self.checks, {"crates/a/src/step.rs"}), [two])
        self.assertEqual(select(self.checks, {"crates/a/src/deep.rs"}), [one])
        self.assertEqual(select(self.checks, {"README.md"}), [])

    def test_reuses_only_identical_inputs(self):
        self.assertEqual(self.run_all()[::2], (0, ["one", "two"]))
        self.assertEqual(self.run_all()[::2], (0, []))
        self.write("crates/a/src/deep.rs", "// changed")
        self.assertEqual(self.run_all()[::2], (0, ["one"]))
        self.write("tools/version.json", "2")
        self.assertEqual(self.run_all()[::2], (0, ["one", "two"]))

    def test_every_kani_harness_has_a_control(self):
        for root, cases in MODULE['KANI_ROOTS'].items():
            paths = MODULE['inputs'](MODULE['ROOT'], root, {})
            found = [name for path in paths if path.endswith('.rs')
                     for name in re.findall(r'#\[kani::proof(?:_for_contract\([^)]*\))?\](?:\s*#\[.*\])*\s*fn (\w+)',
                                            (MODULE['ROOT'] / path).read_text())]
            self.assertCountEqual(found, [case[0] for case in cases], root)
            for _, path, old, new, _ in cases:
                self.assertIn(path, paths)
                source = (MODULE['ROOT'] / path).read_text()
                self.assertNotEqual(mutate(source, old, new), source)

    def test_selects_kani_by_live_inputs_and_driver(self):
        root = 'scripts/checkers/task_cell.rs'
        source = 'crates/ritsu-core-proto/src/task/cell.rs'
        self.write(root, f'#[path = "../../{source}"] mod cell;')
        self.write(source, 'mod step;')
        self.write('crates/ritsu-core-proto/src/task/step.rs', '')
        for path in (source, 'crates/ritsu-core-proto/src/task/step.rs', 'scripts/bootstrap.sh'):
            self.assertEqual(MODULE['select'](self.fresh(), {path}), [root])
        self.assertEqual(MODULE['select'](self.fresh(), {'docs/checkers.md'}), [])

    def test_kani_cache_checks_the_pinned_backend(self):
        root = 'scripts/checkers/task_cell.rs'
        tool = Path(MODULE['KANI'])
        compiler = tool.parent.parent / 'toolchain/bin/rustc'
        backend = tool.with_name('goto-instrument')
        for path in (root, tool, compiler, backend, *MODULE['KANI_INPUTS']):
            self.write(path, '')
        self.fresh().record(root, time.time())
        self.assertTrue(self.fresh().passed(root))
        self.write(backend, 'updated')
        self.assertFalse(self.fresh().passed(root))
        (self.root / compiler).unlink()
        with self.assertRaisesRegex(SystemExit, 'bootstrap.sh --kani'):
            self.fresh().passed(root)

    def test_deleted_inputs_still_select_roots(self):
        for source, root in [('deep', 'one'), ('step', 'two'), ('lib', 'two')]:
            path = f'crates/a/src/{source}.rs'
            (self.root / path).unlink()
            with self.subTest(source=source):
                self.assertEqual(MODULE['select'](self.fresh(), {path}), [f'crates/a/proofs/{root}.rs'])

    def test_raw_literals_and_spaced_include(self):
        self.write('crates/a/proofs/one.rs', 'include ! (r#"../src/deep.rs"#);')
        self.write('crates/a/proofs/two.rs', '#[path = r"../src/deep.rs"] mod shared;')
        self.run_all()
        self.write('crates/a/src/deep.rs', '// edited')
        self.assertEqual(self.run_all()[2], ['one', 'two'])

    def test_tool_and_environment_changes(self):
        name = 'crates/a/proofs/one.rs'
        self.run_all()
        checks = self.fresh()
        checks.environment['VERUS_EXTRA_ARGS'] = '--verify-root'
        self.assertFalse(checks.passed(name))

    def test_replaced_tools(self):
        self.run_all()
        for tool in ('z3', 'rust_verify', 'verus'):
            self.write('tools/' + tool, VERIFIER + '# new version\n')
            with self.subTest(tool=tool):
                self.assertEqual(self.run_all()[2], ['one', 'two'])

    def test_removed_executable_invalidates_pass(self):
        self.run_all()
        (self.root / 'tools/verus').unlink()
        with self.assertRaises(SystemExit):
            self.run_all()

    def test_edit_during_a_run_is_not_stored(self):
        os.utime(self.root / "crates/a/src/step.rs", (time.time() + 60,) * 2)
        self.run_all()
        self.assertEqual(self.run_all()[2], ["two"])

    def test_a_failure_is_reported_and_repeated(self):
        self.write("crates/a/proofs/one.rs", "BROKEN")
        for expected in (["one", "two"], ["one"]):
            code, output, ran = self.run_all()
            self.assertEqual((code, ran), (1, expected))
            self.assertEqual(output.count("Proof of crates/a/proofs/one.rs"), 1)
            self.assertEqual(output.count("automatic trigger"), 1)
            self.assertIn("Failed: crates/a/proofs/one.rs", output)

    def test_broken_control_fails_the_pool_and_prints_its_log(self):
        # The mutation unexpectedly verifies. A passing sibling must not hide it.
        self.write('mutant.rs', 'BROKEN')
        self.write('reject.sh', 'if "$VERUS" mutant.rs; then echo "unexpected pass"; exit 1; fi\necho Rejected')
        self.write('other.sh', 'echo "Rejected another control"')
        self.checks.launcher = lambda: self.checks.verus
        for expected in (0, 1):
            raw = io.BytesIO()
            output = io.TextIOWrapper(raw, write_through=True)
            with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
                code = MODULE['run'](self.checks, ['reject.sh', 'other.sh'], 2)
            text = raw.getvalue().decode()
            self.assertEqual(code, expected, text)
            self.assertIn('Rejected another control', text)
            if expected:
                self.assertIn('unexpected pass', text)
                self.assertIn('Failed: reject.sh', text)
            self.write('mutant.rs', 'correct')

    def test_panic_is_not_a_rejected_rule(self):
        refuse = runpy.run_path(str(Path(__file__).with_name('wrong_rules.py')))['refuse']
        (self.root / '.tools').mkdir()
        self.write('source.rs', 'original')
        self.write('proof.rs', '')
        self.write('tools/verus', '''#!/bin/sh
        if grep -q changed "$(dirname "$1")/source.rs"; then
            echo 'error: assertion failed
verification results:: 0 verified, 1 errors
thread panicked at x'
            exit 101
        fi
        ''')
        refuse.__globals__.update(ROOT=self.root, VERUS=self.checks.verus)
        with self.assertRaisesRegex(SystemExit, 'not refused'):
            refuse('.', 'source.rs', 'proof.rs', [('panic', 'original', 'changed')])

    def test_a_root_can_leave_included_roots_to_their_own_check(self):
        name = "crates/a/proofs/one.rs"
        self.assertEqual(self.checks.command(name)[1:], [name])
        self.write(name, "// verify-module: a\n// verify-module: b\nmod a;")
        self.assertEqual(self.checks.command(name)[1:], [name, "--verify-module", "a", "--verify-module", "b"])

    def test_missing_verifier_is_not_a_pass(self):
        (self.root / "tools/version.json").unlink()
        with self.assertRaises(SystemExit):
            self.run_all()

    def trace(self, output, script):
        runner = str(Path(__file__).with_name("run-proofs.py"))
        return subprocess.run([sys.executable, runner, "--trace", str(output), str(script)], capture_output=True, text=True)

    def test_finds_the_weak_verifier_and_its_suites(self):
        self.assertIsNone(self.checks.weak)
        self.write(MODULE["WEAK"], VERIFIER)
        self.assertEqual(self.fresh().weak, str(self.root / MODULE["WEAK"]))
        self.write(MODULE["SUITES"]["weak-odd"][0], "model=crates/a/irc11/order.rs\n")
        self.write("crates/a/irc11/order.rs", '#[path = "../proofs/two.rs"] mod two;')
        found = MODULE["suites"](self.fresh(), {"crates/a/src/step.rs"})
        self.assertEqual(found, ["weak-even", "weak-odd"])
        self.assertEqual(MODULE["suites"](self.fresh(), {"crates/a/src/deep.rs"}), [])

    def test_a_worktree_shares_passes_with_the_main_checkout(self):
        main = self.root / "main"
        (main / ".tools").mkdir(parents=True)
        (self.root / ".git").write_text(f"gitdir: {main}/.git/worktrees/one\n")
        self.assertEqual(len(self.run_all()[2]), 2)
        self.assertEqual(len(list((main / ".tools/proof-cache/passed").iterdir())), 2)
        self.assertEqual(self.run_all()[2], [])

    def test_script_inputs_are_the_files_it_opened(self):
        output = self.root / "reads.json"
        result = self.trace(output, Path(__file__).with_name("ordered-set.py"))
        self.assertEqual(result.returncode, 0, result.stderr)
        reads = json.loads(output.read_text())["files"]
        self.assertIn("scripts/ordered-set.py", reads)
        self.assertIn("crates/ritsu/src/future/set.rs", reads)

    def test_cached_import_still_tracks_source(self):
        self.write('scripts/helper.py', 'value = 1')
        self.write('scripts/check.py', 'import helper')
        for name in ('run-proofs.py', 'proof_inputs.py', 'kani_checks.py', 'mutate.py'):
            shutil.copy(Path(__file__).with_name(name), self.root / 'scripts')
        for _ in range(2):
            subprocess.run([sys.executable, 'scripts/run-proofs.py', '--trace', 'reads.json', 'scripts/check.py'],
                           cwd=self.root, capture_output=True, check=True)
            self.assertIn('scripts/helper.py', json.loads((self.root / 'reads.json').read_text())['files'])

    def test_generated_root_tracks_modules_only_verus_opens(self):
        (self.root / 'scripts').mkdir()
        for name in ('run-proofs.py', 'proof_inputs.py', 'kani_checks.py', 'mutate.py', 'cached-verus.py'):
            shutil.copy(Path(__file__).with_name(name), self.root / 'scripts')
        self.write('templates/proof.rs', '#[path = "tree/step.rs"] mod step;')
        module = 'crates/a/src/step.rs'
        self.write('scripts/check.py', '''from pathlib import Path
import os, subprocess, tempfile
with tempfile.TemporaryDirectory(dir='.tools') as folder:
    root = Path(folder) / 'proof.rs'
    root.write_text(Path('templates/proof.rs').read_text())
    (root.parent / 'tree').symlink_to(Path('crates/a/src').resolve())
    subprocess.run([os.environ['VERUS'], root], check=True)
''')
        self.write('tools/verus', '''#!/usr/bin/env python3
from pathlib import Path
import sys
root = Path(sys.argv[1])
module = root.parent / 'tree/step.rs'
report = Path(sys.argv[2].split('=', 2)[2])
report.write_text(f'out: {root} {module}\\n')
sys.exit('BROKEN' in module.read_text())
''')
        name = 'scripts/check.py'

        def run():
            return subprocess.run([sys.executable, 'scripts/run-proofs.py', name], cwd=self.root,
                                  env=self.fresh().environment, capture_output=True, text=True)

        first = run()
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertIn('already passed', run().stdout)
        # A cached verifier answer must report dependencies just like a new one.
        self.fresh().trace(name).unlink()
        rebuilt = run()
        self.assertEqual(rebuilt.returncode, 0, rebuilt.stderr)
        self.assertIn(module, self.fresh().inputs(name))
        self.write(module, 'BROKEN')
        last = run()
        self.assertEqual(last.returncode, 1, last.stdout + last.stderr)
        self.assertNotIn('already passed', last.stdout)

    def test_empty_error_message_is_still_a_failure(self):
        script = self.root / 'exit.py'
        for message in ('', 'specific reason'):
            script.write_text(f'raise SystemExit({message!r})')
            result = self.trace(self.root / 'reads.json', script)
            self.assertEqual(result.returncode, 1)
            self.assertIn(message + '\n', result.stderr)

    def test_a_failing_script_names_the_text_that_changed(self):
        output, script = self.root / "reads.json", self.root / "check.py"
        source = Path(__file__).resolve().parents[1] / "crates/ritsu/src/lib.rs"
        script.write_text(f"open({str(source)!r}).read()\nraise ValueError('expected one fn gone(')\n")
        output.write_text(json.dumps({"commit": "0" * 40, "files": {"crates/ritsu/src/lib.rs": "older"}}))
        before = output.read_text()
        result = self.trace(output, script)
        self.assertEqual(result.returncode, 1)
        self.assertIn("expected one fn gone(", result.stderr)
        self.assertIn("Changed since it last passed here", result.stderr)
        self.assertIn("  crates/ritsu/src/lib.rs", result.stderr)
        self.assertEqual(output.read_text(), before)

    def test_every_listed_script_exists(self):
        root = Path(__file__).resolve().parents[1]
        self.assertEqual([s for s in MODULE["SCRIPTS"] if not (root / s).is_file()], [])


if __name__ == "__main__":
    unittest.main()
