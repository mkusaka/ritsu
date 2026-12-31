import contextlib
import csv
import io
import itertools
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import ws_screen as screen


class Screen(unittest.TestCase):
    def test_wire_lengths_and_client_mask(self):
        self.assertEqual(screen.frame(b'*', 2, True, b'\x01\x02\x03\x04'),
                         b'\x82\x81\x01\x02\x03\x04+')
        self.assertEqual(screen.frame(b'0' * 126, 1, True)[:4], b'\x81\x7e\x00\x7e')
        self.assertEqual(screen.frame(b'0' * 65536, 0, True)[:10],
                         b'\x80\x7f\x00\x00\x00\x00\x00\x01\x00\x00')
        for case in screen.CASES:
            self.assertNotEqual(*[reply for _, reply in screen.fixtures(case)])

    def samples(self, path, fault=None, cases=tuple(screen.CASES), seed=0):
        """The fault is (kind, hosts): the first hosts of one ARM64 cell have it."""
        kind, faulty = fault or (None, 0)
        with path.open('w') as stream:
            writer = csv.writer(stream)
            writer.writerow(screen.FIELDS)
            for arch, case in itertools.product(screen.ARCHES, cases):
                for host, turn, arm in itertools.product(range(1, screen.hosts(case) + 1), range(screen.ROUNDS), screen.ARMS):
                    rate, cpu, p99, client = 2000, 100, 200, .3
                    if (arch, case) == ('aarch64', 'paced-64') and host <= faulty:
                        new = arm.startswith('candidate')
                        if kind == 'missing' and arm == 'present2':
                            continue
                        if (kind, arm) == ('one-build', 'present2'):
                            cpu = 108
                        if kind in ('loss', 'big-loss') and new:
                            cpu = 104 if kind == 'loss' else 125
                        if kind == 'stall' and new:
                            p99 = 900
                        if kind == 'overload' and new or kind == 'slow-host' and arm == 'present':
                            rate = 1900
                        if kind == 'two-rounds' and turn < 2 or kind == 'peer' and turn < 3:
                            client = .8
                    writer.writerow((arch, host, case, turn, arm, 6000 + seed, rate, cpu, p99, client, 10))

    def decide(self, *faults, cases=tuple(screen.CASES)):
        with tempfile.TemporaryDirectory() as tmp:
            paths = [Path(tmp) / f'{i}.csv' for i in range(len(faults))]
            for i, (path, fault) in enumerate(zip(paths, faults, strict=True)):
                self.samples(path, fault, cases, i)
            with contextlib.redirect_stdout(io.StringIO()) as text:
                return screen.judge(paths, cases), text.getvalue()

    def test_verdict_per_cell(self):
        for cases in (tuple(screen.CASES), ('binary-4',)):
            code, text = self.decide(None, cases=cases)
            self.assertEqual(code, 0)
            self.assertIn(f'verdict: {3 * len(cases)} pass, 0 miss, 0 undecided', text)
        cell = 'paced-64 cpu_ns_message aarch64,'
        host = 'aarch64/1.1/paced-64'
        for fault, code, lines in [
            # The median over the 25 hosts decides, but one host may not lose more than its cap.
            (('loss', 12), 0, [f'pass: {cell} 25 hosts, candidate/present 1.000 (1.000 to 1.040)']),
            (('loss', 13), 1, [f'miss: {cell} 25 hosts, candidate/present 1.040']),
            (('big-loss', 1), 1, [f'miss: {cell}', 'verdict: 14 pass, 1 miss']),
            (('stall', 12), 0, []),
            (('stall', 13), 1, ['miss: paced-64 p99_ns']),
            # Half of the offset of one control build stays in the ratio.
            (('one-build', 12), 0, [f'pass: {cell}', 'present2/present 1.000 (1.000 to 1.080)']),
            (('two-rounds', 25), 0, [f'{host} 8 of 10 rounds valid']),
            (('peer', 2), 0, [f'{host} 7 of 10 rounds valid', f'pass: {cell} 23 hosts']),
            (('peer', 3), 2, [f'undecided: {cell} 22 hosts', '3 undecided', 'repeat: paced-64\n']),
            (('missing', 3), 2, [f'{host} 0 of 10 rounds valid', 'present2=10']),
            (('missing', 25), 2, [f'undecided: {cell} no host']),
            (('slow-host', 3), 2, ['3 undecided']),
            # A candidate that did not serve the load has failed.
            (('overload', 13), 1, ['miss: paced-64 messages_s']),
        ]:
            with self.subTest(fault=fault):
                got, text = self.decide(fault)
                self.assertEqual(got, code, text)
                for line in lines:
                    self.assertIn(line, text)

    def test_repeats_count_together(self):
        self.assertEqual(self.decide(('peer', 3), None)[0], 0)
        self.assertEqual(self.decide(('big-loss', 1), None)[0], 1)
        with tempfile.TemporaryDirectory() as tmp:
            first, repeat = Path(tmp) / 'first.csv', Path(tmp) / 'repeat.csv'
            self.samples(first, ('peer', 3))
            self.samples(repeat, cases=('paced-64',))
            with contextlib.redirect_stdout(io.StringIO()) as text:
                self.assertEqual(screen.judge([first, repeat]), 0)
            self.assertIn('pass: paced-64 cpu_ns_message aarch64, 47 hosts', text.getvalue())
            empty = [Path(tmp) / f'empty{i}.csv' for i in (1, 2)]
            for path in empty:
                path.write_text(','.join(screen.FIELDS) + '\n')
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(screen.judge([first, repeat, *empty]), 0)
            with self.assertRaisesRegex(ValueError, 'same samples twice'):
                screen.judge([first, first])

    def test_late_start_costs_one_sample(self):
        calls = iter(itertools.product(screen.CASES, range(screen.ROUNDS), screen.ARMS))

        def sample(bins, arm, case, *_):
            if (case, next(calls)[1], arm) == ('binary-4', 3, 'candidate'):
                raise screen.LateStart
            return (1, 2, 3, 4, 5, 6)

        with (patch.object(screen, 'sample', sample), patch.dict(screen.os.environ, GITHUB_ACTIONS='true'),
              patch.object(screen.os, 'sched_getaffinity', lambda _: range(4), create=True),
              contextlib.redirect_stdout(io.StringIO()) as text,
              contextlib.redirect_stderr(io.StringIO()) as errors):
            screen.measure({arm: Path(arm) for arm in screen.ARMS}, 1, tuple(screen.CASES), False)
        self.assertEqual(len(text.getvalue().splitlines()),
                         len(screen.CASES) * screen.ROUNDS * len(screen.ARMS))
        self.assertIn('binary-4/3/candidate', errors.getvalue())

    def test_client_limits(self):
        row = {'client_cpu_fraction': .4, 'launch_p99_ns': 10, 'messages_s': 2000}
        for case, arm, change, over in [
            ('binary-4', 'candidate', {'launch_p99_ns': 600_000}, False),
            ('paced-64', 'candidate', {'launch_p99_ns': 600_000}, True),
            ('paced-64', 'candidate', {'messages_s': 1900}, False),
            ('paced-64', 'present2', {'messages_s': 1900}, True),
            ('binary-4', 'candidate2', {'client_cpu_fraction': .8}, True),
        ]:
            self.assertEqual(screen.over_limit(case, arm, row | change), over)


if __name__ == '__main__':
    unittest.main(verbosity=2)
