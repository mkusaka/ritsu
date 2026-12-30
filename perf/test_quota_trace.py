"""Synthetic checks for the one-CPU trace reducer. No timing or kernel required."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from defaults import Failure
from quota_trace import RECORD, analyze, probes


class QuotaTrace(unittest.TestCase):
    def test_probes_share_the_user_clock_and_filter_server_threads(self):
        source = probes(0, 1234, [1, 2])
        self.assertEqual(source.count('nsecs(monotonic)'), 5)
        self.assertIn('/args.pid == 1 || args.pid == 2/', source)
        self.assertIn('/cpu == 0/', source)
        self.assertIn('skc_num == 1234', source)

    def test_paired_request_stage_accounting(self):
        with TemporaryDirectory() as directory:
            path = Path(directory)
            trace = ('S 10 0 1 0\nstart\nS 20 1 2 1\nK 22 1000\nA 30 1\n'
                     'S 40 2 1 256\nI 41 1 1\nS 50 1 2 0\nend\nS 80 2 3 1\n'
                     'S 90 3 1 1\nS 95 1 3 0\nS 100 3 1 0\n\n')
            (path / 'kernel.txt').write_text(trace)
            (path / 'client-0.tsv').write_text('33\t70\t60\n')
            for stage in ('before', 'after'):
                (path / f'{stage}-threads.json').write_text(json.dumps(
                    {'1': {'name': 'events'}, '2': {'name': 'polls'}, '3': {'name': 'lookout'}}))
            for tid, rows in ((1, [(42, 0, 'W')]), (2, [(52, 0, 'P'), (55, 33, 'R')])):
                (path / f'server-{tid}.bin').write_bytes(b''.join(RECORD.pack(ns, seq, tid, 1000, ord(kind))
                                                                  for ns, seq, kind in rows))
            stats = analyze(path, 1)
            want = dict(end_to_end=60, cpu_before_wake=10, ready_to_wake_other=10,
                        cpu_after_wake=8, wake_to_poll_other=2, no_matching_wake_other=0, outside_ready_to_poll=30)
            self.assertEqual({k: round(stats[f'trace_p99_band_{k}_us'] * 1000) for k in want}, want)
            self.assertEqual(stats['trace_joined'], 1)
            threads = json.loads((path / 'summary.json').read_text())['threads']
            self.assertEqual(threads['1']['wakes'], 1)
            self.assertEqual(threads['3']['unknown_off_cpu_intervals'], 1)
            with self.assertRaisesRegex(Failure, r'boundaries \(start=1, end=0\)'):
                (path / 'kernel.txt').write_text(trace.replace('end\n', ''))
                analyze(path, 1)
            with self.assertRaisesRegex(Failure, 'request joins 0/1'):
                (path / 'kernel.txt').write_text(trace.replace('A 30 1\n', ''))
                analyze(path, 1)
            with self.assertRaisesRegex(Failure, 'request joins 0/1'):
                (path / 'kernel.txt').write_text(trace.replace('K 22 1000\n', ''))
                analyze(path, 1)


if __name__ == '__main__':
    unittest.main()
