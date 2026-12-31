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
        """A fault ends with the number of hosts that have it. Paced ARM64 cells get it."""
        kind, hosts = (fault[:-1], int(fault[-1])) if fault else ('', 0)
        with path.open('w') as stream:
            writer = csv.writer(stream)
            writer.writerow(screen.FIELDS)
            for arch, host, case, turn, arm in itertools.product(
                screen.ARCHES, (1, 2, 3), cases, range(screen.ROUNDS), screen.ARMS
            ):
                cpu = 90 if arm == 'candidate' and case == 'binary-4' else 100
                rate, client = 2000, .3
                if arch == 'aarch64' and case == 'paced-64' and host > 3 - hosts:
                    if (kind, arm) == ('missing', 'tungstenite'):
                        continue
                    if (kind, arm) in (('drift', 'duplicate'), ('drifted-miss', 'duplicate'),
                                       ('drifted-miss', 'candidate'), ('regression', 'candidate')):
                        cpu = 104
                    if (kind, arm) in (('overload', 'candidate'), ('slow-host', 'present')):
                        rate = 1900
                    if arm == 'tungstenite' and turn < {'two-rounds': 2, 'client': 3}.get(kind, 0):
                        client = .8
                writer.writerow((arch, host, case, turn, arm, 6000 + seed, rate, cpu, 40_000, client, 20_000))

    def judge(self, fault=None, cases=tuple(screen.CASES)):
        with tempfile.TemporaryDirectory() as tmp, contextlib.redirect_stdout(io.StringIO()) as text:
            path = Path(tmp) / 'samples.csv'
            self.samples(path, fault, cases)
            return screen.judge([path], cases), text.getvalue()

    def test_verdict_per_cell(self):
        for cases in (tuple(screen.CASES), ('binary-4',)):
            code, text = self.judge(cases=cases)
            self.assertEqual(code, 0)
            self.assertIn('benefit on every decided host: binary-4 cpu_ns_message', text)
            self.assertIn(f'verdict: {3 * len(cases)} pass, 0 miss, 0 undecided', text)
        host = 'aarch64/1.3/paced-64'
        cell = 'paced-64 cpu_ns_message, decided hosts: x86_64 3, aarch64'
        for fault, code, lines in [
            # One undecided host of three does not matter, two do.
            ('drift1', 0, ['undecided: duplicate drift', f'pass: {cell} 2']),
            ('drift2', 2, [f'undecided: {cell} 1', 'verdict: 14 pass, 0 miss, 1 undecided', 'repeat: paced-64\n']),
            ('drifted-miss1', 0, [f'pass: {cell} 2']),
            ('drifted-miss2', 2, [f'undecided: {cell} 1']),
            ('two-rounds2', 0, [f'{host} 8 of 10 rounds valid', 'tungstenite=2', f'pass: {cell} 3']),
            ('client1', 0, [f'{host} 7 of 10 rounds valid', f'pass: {cell} 2']),
            ('client2', 2, ['3 undecided']),
            ('missing2', 2, [f'{host} 0 of 10 rounds valid', 'tungstenite=10', '3 undecided']),
            ('slow-host2', 2, ['3 undecided']),
            # One decided miss is enough, also in a candidate that did not serve the load.
            ('regression1', 1, [f'miss: {cell} 3']),
            ('overload1', 1, ['miss: paced-64 messages_s']),
        ]:
            with self.subTest(fault=fault):
                got, text = self.judge(fault)
                self.assertEqual(got, code, text)
                for line in lines:
                    self.assertIn(line, text)

    def test_repeats_count_together(self):
        with tempfile.TemporaryDirectory() as tmp:
            first, repeat = Path(tmp) / 'first.csv', Path(tmp) / 'repeat.csv'
            for fault, again, code in [('drift2', None, 0), ('regression1', None, 1), ('drift2', 'regression1', 1)]:
                self.samples(first, fault)
                self.samples(repeat, again, ('paced-64',), seed=1)
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(screen.judge([first, repeat]), code)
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
            screen.measure(Path('p'), Path('c'), 1, tuple(screen.CASES), False)
        self.assertEqual(len(text.getvalue().splitlines()),
                         len(screen.CASES) * screen.ROUNDS * len(screen.ARMS))
        self.assertIn('binary-4/3/candidate', errors.getvalue())

    def test_client_limits(self):
        row = {'client_cpu_fraction': .3, 'launch_p99_ns': 10, 'messages_s': 2000}
        for case, arm, change, over in [
            ('binary-4', 'candidate', {'launch_p99_ns': 600_000}, False),
            ('paced-64', 'candidate', {'launch_p99_ns': 600_000}, True),
            ('paced-64', 'candidate', {'messages_s': 1900}, False),
            ('paced-64', 'present', {'messages_s': 1900}, True),
            ('binary-4', 'tungstenite', {'client_cpu_fraction': .8}, True),
        ]:
            self.assertEqual(screen.over_limit(case, arm, row | change), over)


if __name__ == '__main__':
    unittest.main(verbosity=2)
