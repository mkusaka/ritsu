"""Exercise the artifact reader, including host and pair agreement."""
import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest

import paired_readiness as screen


class Verdict(unittest.TestCase):
    def check(self, expected, change):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for host in screen.base.HOSTS:
                with (root / f'x86_64-{host}.jsonl').open('w') as out:
                    for case in screen.CASES:
                        for pair in range(screen.ROUNDS):
                            for arm in screen.ARMS:
                                row = dict(p50_us=50, p99_us=100, p999_us=150,
                                           cpu_us=100, per_second=100, attempts=screen.HELP, timeouts=0)
                                if arm == 'trial':
                                    if case == 'http-paced':
                                        row['cpu_us'] = 97
                                    change(row, host, case, pair)
                                    if not row:
                                        continue
                                print(json.dumps([case, pair, arm, row]), file=out)
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(screen.verdict(root, 'x86_64'), expected)
                self.assertIn('missing', screen.verdict(root, 'aarch64'))

    def test_win_at_boundary(self):
        self.check('win', lambda row, h, c, i: row.update(p99_us=103, per_second=97))

    def test_throughput_loss_overrides_gain(self):
        self.check('loss', lambda row, h, c, i: row.update(per_second=96))

    def test_help_loss(self):
        self.check('loss', lambda row, h, c, i: c == 'help' and row.update(p999_us=160))

    def test_mixed_hosts(self):
        self.check('inconclusive: mixed', lambda row, h, c, i: h == 2 and row.update(p99_us=105))

    def test_mixed_pairs(self):
        self.check('inconclusive: mixed', lambda row, h, c, i: i < 3 and row.update(p99_us=105))

    def test_missing_pair(self):
        self.check('inconclusive: missing or malformed pair',
                   lambda row, h, c, i: h == 3 and c == 'fresh' and i == 4 and row.clear())

    def test_no_service_gain(self):
        self.check('inconclusive: no gain', lambda row, h, c, i: row.update(cpu_us=98, per_second=110))

    def test_missing_metric(self):
        self.check('inconclusive: invalid sample or timeout', lambda row, h, c, i: row.pop('p50_us'))

    def test_timeout(self):
        self.check('inconclusive: invalid sample or timeout', lambda row, h, c, i: row.update(timeouts=1))


if __name__ == '__main__':
    unittest.main()
