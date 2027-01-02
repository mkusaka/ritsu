"""Check that one job runs and reports each of its suites, with a stand-in for check.sh."""
from contextlib import redirect_stdout
import io
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest import mock

SCRIPTS = Path(__file__).resolve().parent
# A complete run of CI sets such variables, and the tests choose their own.
for name in [n for n in os.environ if n.startswith(("RITSU_", "VERUS", "IRC11_"))]:
    del os.environ[name]
# Suites pass, fail, hang or print what they see.
CHECK = """echo "output of $1"
case $1 in
  stable) exit 0 ;;
  features) exit 3 ;;
  weak-even|models) echo "$1 sees ${IRC11_VERUS:-nothing}" ;;
  comparison) echo "token=${GITHUB_TOKEN:-none} fresh=${RITSU_PROOF_FRESH:-no}" ;;
  miri-*) echo "target=$CARGO_TARGET_DIR"; touch "$RITSU_CI_OUT/$1.started"
    for _ in $(seq 100); do [ -e "$RITSU_CI_OUT/miri-io.started" ] && [ -e "$RITSU_CI_OUT/miri-sync.started" ] && exit 0; sleep 0.1; done
    exit 9 ;;
esac
"""


class Run(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        (self.root / "scripts").mkdir()
        (self.root / "scripts/check.sh").write_text(CHECK)
        self.run = runpy.run_path(str(SCRIPTS / "ci-run.py"))
        self.rules = dict(runpy.run_path(str(SCRIPTS / "ci-select.py")))
        for function in ("main", "run_all"):
            self.run[function].__globals__["ROOT"] = self.root

    def job(self, *arguments, known=()):
        rules = self.rules | {
            "Tree": lambda *a: None, "tree": dict, "keys": lambda source: {s: f"key{n:09}" for n, s in enumerate(self.rules["SUITES"])},
            "known_passes": lambda wanted: set(known) & wanted.keys()}
        output, summary = self.root / "output", self.root / "summary"
        environment = {"GITHUB_OUTPUT": str(output), "GITHUB_STEP_SUMMARY": str(summary), "GITHUB_TOKEN": "secret",
                       "GITHUB_RUN_ID": "7", "GITHUB_RUN_ATTEMPT": "1"}
        # A suite that runs alone writes to the terminal. Here it writes to a file instead.
        started = lambda command, env, log=None: real(command, env, log or sink, 1, self.root)
        real, printed = self.real, io.TextIOWrapper(io.BytesIO(), write_through=True)
        with open(self.root / "log", "ab") as sink, mock.patch.dict(os.environ, environment), mock.patch("sys.stdout", printed), \
                mock.patch.dict(self.run["run_all"].__globals__, {"execute": started}), \
                mock.patch("subprocess.run", return_value=mock.Mock(stdout="c" * 40, returncode=0)):
            code = self.run["main"](list(arguments), rules)
        text = printed.buffer.getvalue().decode() + (self.root / "log").read_text()
        record = output.read_text().split("record=")[-1].strip() if output.exists() else ""
        return code, text, self.rules["parse_record"](record) if record else None, summary.read_text() if summary.exists() else ""

    @property
    def real(self):
        return runpy.run_path(str(SCRIPTS / "ci-run.py"))["execute"]

    def test_job_listing_reports_both_pages_once_and_uses_dispatch_expectations(self):
        report = runpy.run_path(str(SCRIPTS / 'ci-jobs.py'))['report']
        def job(id, name, conclusion, status='completed'):
            return dict(id=id, name=name, conclusion=conclusion, status=status)
        pages = [dict(total_count=4, jobs=group) for group in (
            [job(1, 'pass', 'success'), job(2, 'broken on first page', 'failure')],
            [job(3, 'cancelled on second page', 'cancelled'), job(4, 'skipped', 'skipped')],
        )]
        fetch = mock.Mock(side_effect=[json.dumps(pages),
                                      'test result: ok. 7 passed; 0 failed\n'
                                      '2027-01-02T00:00:00.000Z \x1b[31merror[E0000]: decisive\x1b[0m\n'
                                      '##[error]Process completed with exit code 1',
                                      subprocess.CalledProcessError(1, 'gh')])
        route = 'repos/test/ritsu/actions/runs/7/jobs?per_page=100'
        with redirect_stdout(io.StringIO()) as output:
            self.assertEqual(report(route, ['pass', 'skipped', 'not scheduled'], fetch), 1)
        text = output.getvalue()
        for line in ('decisive', 'failure: broken on first page', 'cancelled: cancelled on second page',
                     'No decisive line', 'missing: skipped', 'missing: not scheduled'):
            self.assertIn(line, text)
        self.assertNotIn('exit code 1', text)
        self.assertNotIn('0 failed', text)
        self.assertNotIn('\x1b', text)
        self.assertEqual(fetch.call_args_list, [mock.call(route, '--paginate', '--slurp'),
                         mock.call('repos/test/ritsu/actions/jobs/2/logs', '--allow-escape-sequences'),
                         mock.call('repos/test/ritsu/actions/jobs/3/logs', '--allow-escape-sequences')])

    def test_all_run_although_one_fails(self):
        code, text, record, summary = self.job("features", "stable", "comparison")
        self.assertEqual(code, 1)
        self.assertEqual({s: ok for s, (ok, _) in record["results"].items()}, {"features": False, "stable": True, "comparison": True})
        self.assertEqual(record["commit"], "c" * 12)
        self.assertIn("::error title=features failed::features FAILED (exit 3)", text)
        self.assertIn("| features | **failed** |", summary)
        self.assertIn("| stable | passed |", summary)

    def test_together(self):
        # Each of the two waits for the other one.
        code, text, record, _ = self.job("miri-io", "miri-sync")
        self.assertEqual(code, 0, text)
        self.assertIn("target-miri-io", text)
        self.assertIn("target-miri-sync", text)
        self.assertEqual(len(record["results"]), 2)

    def test_both_miri_models_keep_every_target_and_propagate_failure(self):
        (self.root / "scripts/check.sh").write_text((SCRIPTS / "check.sh").read_text())
        # Record each invocation without installing Miri. Fail just one background process.
        stub = '''
        timeout() {
            echo "$MIRIFLAGS $*" >> "${CARGO_TARGET_DIR##*/}"
            [[ $MIRIFLAGS == *tree* || $* != *room_check* ]] || return 7
        }
        export -f timeout
        bash scripts/check.sh miri-proto
        '''
        result = subprocess.run(["bash", "-c", stub], cwd=self.root)
        self.assertEqual(result.returncode, 7)
        parts = [p for p in self.root.iterdir() if p.is_file()]
        self.assertEqual(len(parts), 8)
        calls = [line for p in parts for line in p.read_text().splitlines()]
        for tree in (False, True):
            runs = [line for line in calls if ("-Zmiri-tree-borrows" in line) == tree]
            for line in runs:
                self.assertIn("-Zmiri-strict-provenance", line)
                self.assertIn(" 900 cargo +nightly miri test --locked -p ritsu-core-proto", line)
            self.assertEqual(sum(" --lib " in line for line in runs), 1)
            self.assertCountEqual([arg.split()[0] for line in runs for arg in line.split("--test ")[1:]],
                                  ("task_history runtime groups group_check room_check scopes term_check "
                                   "blocking_wakers shutdown shutdown_compat threads closing_check closing_links "
                                   "limit readiness readiness_check net ritsu_sockets hostile_wakers inspect sockets sockets").split())

    def test_known_passes(self):
        code, text, record, summary = self.job("stable", "features", known=["features"])
        self.assertEqual((code, list(record["results"])), (0, ["stable"]))
        self.assertIn("| features | passed before with the same inputs |", summary)
        # Nothing ran, so there is nothing to record.
        (self.root / "output").unlink()
        self.assertEqual(self.job("features", known=["features"])[:1] + self.job("features", known=["features"])[2:3], (0, None))

    def test_verifier_and_job_peaks(self):
        events, report = self.root / 'events', self.root / 'peaks'
        events.write_text('123 start io-controls root.rs\n')
        stop = mock.Mock()
        def finish():
            with events.open('a') as stream:
                stream.write('123 end 1.250 1\n')
            return True
        steps = iter([lambda: False, finish])
        stop.wait.side_effect = lambda _: next(steps)()
        with mock.patch.dict(self.run['monitor'].__globals__, {'resident': lambda: lambda pid: 512 if pid == 123 else 1024}), \
                mock.patch('os.sysconf', return_value=4096), mock.patch.dict(os.environ, {'GITHUB_STEP_SUMMARY': str(self.root / 'summary')}):
            self.run['monitor'](events, stop, report)
        self.assertIn('root.rs #1` | 1.250 | 1 | 2 | 4 |', report.read_text())
        self.assertEqual(report.read_text(), (self.root / 'summary').read_text())

    def test_a_record_that_arrives_in_pieces(self):
        # The second piece looks like a record of its own.
        pieces = ['123 start weak-io-control', 's --crate-type=lib root.rs\n123 end 1.2', '50 1\n']
        for lost in (0, 1):
            events, report = self.root / f'events{lost}', self.root / f'peaks{lost}'
            events.touch()
            steps = iter(pieces[:len(pieces) - lost])
            stop = mock.Mock()
            def wait(_):
                piece = next(steps, None)
                if piece:
                    with events.open('a') as stream:
                        stream.write(piece)
                return piece is None
            stop.wait.side_effect = wait
            with mock.patch.dict(self.run['monitor'].__globals__, {'resident': lambda: lambda pid: 512}), \
                    mock.patch('os.sysconf', return_value=4096):
                if lost:
                    with self.assertRaisesRegex(ValueError, 'unfinished verifier record'):
                        self.run['monitor'](events, stop, report)
                else:
                    self.run['monitor'](events, stop, report)
                    self.assertIn('`weak-io-controls --crate-type=lib root.rs #1` | 1.250 | 1 |', report.read_text())

    def test_complete_run(self):
        code, text, record, summary = self.job("--full", "features", "comparison", known=["features"])
        self.assertEqual(code, 1)
        self.assertIn("Selection would have skipped this failure", text)
        self.assertIn("fresh=1", text)

    def test_token(self):
        self.assertIn("token=none fresh=no", self.job("comparison")[1])

    def test_weak_verifier(self):
        with mock.patch.dict(os.environ, {"IRC11_VERUS": "weak"}):
            text = self.job("weak-even", "models")[1]
        self.assertIn("weak-even sees weak", text)
        self.assertIn("models sees nothing", text)

    def test_unknown_suite(self):
        code, text, record, _ = self.job("gone")
        self.assertEqual((code, record), (0, None))
        self.assertIn("This commit has no suite gone", text)

    def test_hanging_suite(self):
        with open(os.devnull, "wb") as log:
            code, seconds = self.real(["bash", "-c", "sleep 60 & sleep 60"], dict(os.environ), log, 0.01, self.root)
        self.assertEqual(code, "timeout")
        self.assertLess(seconds, 20)


if __name__ == "__main__":
    unittest.main()
