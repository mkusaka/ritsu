import contextlib
import csv
import io
import itertools
from pathlib import Path
import tempfile
import unittest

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

    def judge(self, fault=None):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'samples.csv'
            with path.open('w') as stream:
                writer = csv.writer(stream)
                writer.writerow(screen.FIELDS)
                for arch, host, case, turn, arm in itertools.product(
                    ('x86_64', 'aarch64'), ('1', '2', '3'), screen.CASES, range(screen.ROUNDS), screen.ARMS
                ):
                    cpu = 90 if arm == 'candidate' and case == 'binary-4' else 100
                    rate, client = 2000, .3
                    if (arch, host, case) == ('aarch64', '3', 'paced-64'):
                        if fault == 'missing' and arm == 'tungstenite':
                            continue
                        if (fault, arm) in (('duplicate', 'duplicate'), ('regression', 'candidate')):
                            cpu = 104
                        if (fault, arm) in (('overload', 'candidate'), ('host', 'present')):
                            rate = 1900
                    if (arch, case) == ('x86_64', 'text-64') and arm == 'tungstenite' and isinstance(fault, int):
                        client = .8 if turn < fault else .3
                    if fault == 'client' and arm == 'tungstenite':
                        client = .8
                    writer.writerow((arch, host, case, turn, arm, 6000, rate, cpu, 40_000, client, 20_000))
            with contextlib.redirect_stdout(io.StringIO()) as text:
                return screen.judge([path]), text.getvalue()

    def test_paired_verdict(self):
        self.assertEqual(self.judge()[0], 0)
        cell = 'aarch64/3/paced-64'
        for fault, code, lines in [
            ('regression', 1, ['miss: aarch64 paced-64 cpu_ns_message']),
            # The peer offered the load, so a candidate that did not serve it has missed.
            ('overload', 1, ['miss: aarch64 paced-64 messages_s']),
            ('host', 2, [f'invalid: {cell}']),
            ('missing', 2, [f'{cell} 0 of 10 rounds valid', 'tungstenite=10', f'invalid: {cell}']),
            ('duplicate', 2, [f'invalid: {cell} cpu_ns_message: duplicate drift 1.040']),
            (2, 0, ['x86_64/1/text-64 8 of 10 rounds valid', 'tungstenite=2']),
            (3, 2, [f'invalid: x86_64/{host}/text-64' for host in (1, 2, 3)]),
            ('client', 2, [f'invalid: {arch}/{host}/{case}' for arch in ('x86_64', 'aarch64')
                           for host in (1, 2, 3) for case in screen.CASES]),
        ]:
            with self.subTest(fault=fault):
                got, text = self.judge(fault)
                self.assertEqual(got, code, text)
                for line in lines:
                    self.assertIn(line, text)
                if code != 2:
                    self.assertNotIn('invalid:', text)
                self.assertIn('x86_64 text-4096-fragments p99_ns', text)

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
