"""Synthetic checks for the request trace reducer. No timing or kernel required."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from busy_worker import qualified
from defaults import Failure
from quota_trace import RECORD, analyze, probes, schedule
from single_trace import Single


class QuotaTrace(unittest.TestCase):
    def test_probes_share_the_user_clock_and_filter_server_threads(self):
        source = probes([0, 2], 1234, [1, 2])
        self.assertEqual(source.count('nsecs(monotonic)'), 6)
        self.assertIn('/args.pid == 1 || args.pid == 2/', source)
        self.assertIn('/cpu == 0 || cpu == 2/', source)
        self.assertIn('skc_num == 1234', source)

    def test_paired_request_stage_accounting(self):
        with TemporaryDirectory() as directory:
            path = Path(directory)
            trace = ('S 10 0 1 0\nstart\nS 20 1 2 1\nK 22 1000\nA 30 1\n'
                     'S 40 2 1 256\nI 41 1 1\nS 50 1 2 0\nend\nS 80 2 3 1\n'
                     'S 90 3 1 1\nS 95 1 3 0\nS 100 3 1 0\n\n')
            (path / 'kernel.txt').write_text(trace)
            (path / 'client-0.tsv').write_text('33\t70\t60\t3\n')
            for stage in ('before', 'after'):
                (path / f'{stage}-threads.json').write_text(json.dumps(
                    {'1': {'name': 'events'}, '2': {'name': 'polls'}, '3': {'name': 'lookout'}}))
            for tid, records in ((1, [(42, 0, 1000, 'W')]),
                                 (2, [(51, 0, 0, 'B'), (52, 0, 0, 'E'), (52, 0, 1000, 'P'), (55, 33, 1000, 'R')])):
                (path / f'server-{tid}.bin').write_bytes(b''.join(RECORD.pack(ns, seq, tid, port, ord(kind))
                                                                  for ns, seq, port, kind in records))
            stats = analyze(path, 1)
            want = dict(end_to_end=60, cpu_before_wake=10, ready_to_wake_other=10,
                        cpu_after_wake=8, wake_to_poll_other=2, no_matching_wake_other=0, outside_ready_to_poll=27,
                        exchange_start_to_ready=9, poll_to_frame_read=3, frame_read_to_client=15)
            self.assertEqual(stats['trace_p99_band_counted_launch_us'], .003)
            self.assertEqual(stats['trace_p99_band_epoll_exit'], 1)
            self.assertEqual(stats['trace_p99_band_fresh_compute_after_wake'], 1)
            self.assertEqual({k: round(stats[f'trace_p99_band_{k}_us'] * 1000) for k in want}, want)
            self.assertEqual(stats['trace_joined'], 1)
            threads = json.loads((path / 'summary.json').read_text())['threads']
            self.assertEqual(threads['1']['wakes'], 1)
            self.assertEqual(threads['3']['unknown_off_cpu_intervals'], 2)
            single = Single(path / 'single', [0], [1], 3)
            single.extra_probes([1, 2])
            (path / 'kernel.txt').write_text(trace + 'E 19 1\nD 24 1\n')
            analyze(path, 1, diagnostic=single)
            self.assertEqual((single.path / 'requests.csv').read_text().splitlines()[1],
                             '33,10,22,19,24,30,40,41,42,52,55,70,1,2,,0')
            single.path.rename(path / 'plant')
            single.path = path / 'plant'
            with self.assertRaisesRegex(Failure, 'no planted spike'):
                analyze(path, 1, diagnostic=single)
            with self.assertRaisesRegex(Failure, r'boundaries \(start=1, end=0\)'):
                (path / 'kernel.txt').write_text(trace.replace('end\n', ''))
                analyze(path, 1)
            with self.assertRaisesRegex(Failure, 'request joins 0/1'):
                (path / 'kernel.txt').write_text(trace.replace('A 30 1\n', ''))
                analyze(path, 1)
            with self.assertRaisesRegex(Failure, 'request joins 0/1'):
                (path / 'kernel.txt').write_text(trace.replace('K 22 1000\n', ''))
                analyze(path, 1)
            (path / 'kernel.txt').write_text(trace)
            (path / 'client-0.tsv').write_text('33\t70\t60\t13\n')
            with self.assertRaisesRegex(Failure, 'request joins 0/1'):
                analyze(path, 1)

    def test_runnable_wait_follows_a_migrated_tid(self):
        cpus = {
            0: [(10, 0, 1, 0), (20, 1, 0, 256), (32, 0, 2, 0)],
            1: [(15, 0, 2, 0), (25, 2, 1, 0), (36, 1, 0, 1)],
        }
        running, waiting, unknown, idle = schedule(cpus, {1: [], 2: []}, {1, 2})
        self.assertEqual(running[1].between(10, 36), 21)
        self.assertEqual(waiting[1].between(10, 36), 5)
        self.assertEqual(idle[0].between(20, 32), 12)
        self.assertFalse(unknown)
        cpus[1][1] = (19, 2, 1, 0)
        with self.assertRaisesRegex(Failure, 'overlapping CPU slices'):
            schedule(cpus, {1: [], 2: []}, {1, 2})

    def test_trace_qualification_does_not_ignore_perturbation_or_pacing(self):
        row = dict(per_second=5000, p99_us=200, launch_p99_us=20, near=0)
        self.assertTrue(qualified(row, row | {'p99_us': 180}, paced=True))
        self.assertFalse(qualified(row, row | {'p99_us': 250}, paced=True))
        self.assertFalse(qualified(row, row | {'near': .10}, paced=True))
        self.assertFalse(qualified(row, row | {'launch_p99_us': 101}, paced=True))
        self.assertFalse(qualified(row, row | {'per_second': 4900}, paced=False))


if __name__ == '__main__':
    unittest.main()
