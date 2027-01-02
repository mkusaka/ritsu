import csv
import io
import itertools
import math
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import http1_profile as profile
import http1_screen as h1
from h2_count import exclusive


class Screen(unittest.TestCase):
    def test_text_reply_requires_its_content_type(self):
        _, body = h1.fixture('text1')
        length = f'content-length: {len(body)}\r\n'.encode()
        start = b'HTTP/1.1 200 OK\r\nDate: Sat, 02 Jan 2027 00:00:00 GMT\r\n'
        h1.read_reply(io.BytesIO(start + h1.TEXT_TYPE + length + b'\r\n' + body), body, length, h1.TEXT_TYPE)
        with self.assertRaises(ValueError):
            h1.read_reply(io.BytesIO(start + length + b'\r\n' + body), body, length, h1.TEXT_TYPE)

    def test_book_rule_uses_cpu_duplicate_for_both_metrics(self):
        case = 'get1-train'
        pairs = lambda ratio: [(math.log(ratio), 0)] * h1.hosts(case)
        self.assertEqual(h1.book_decide(case, 'cpu_ns_request', pairs(1.01), 1.01), 'pass')
        self.assertEqual(h1.book_decide(case, 'cpu_ns_request', pairs(1.011), 1), 'miss')
        self.assertEqual(h1.book_decide(case, 'p99_ns', pairs(1.051), 1.011), 'undecided')
        self.assertEqual(h1.book_decide(case, 'p99_ns', pairs(1.051), 1), 'miss')

    def test_profile_slopes_and_screen_depths(self):
        for depth, mode in zip(profile.DEPTHS, ('serial', 'train'), strict=True):
            self.assertIn(f'get1-{mode}', h1.CASES)
            self.assertEqual(h1.DEPTH[mode], depth)
            self.assertTrue(all(n % depth == 0 for n in profile.SAMPLES))
        pair = profile.slopes([700, 1980, 4540])
        self.assertEqual(pair, (10, 10))
        self.assertTrue(profile.stable(pair))
        self.assertFalse(profile.stable((10, 11)))
        self.assertFalse(profile.stable((0, 0)))

    def test_exclusive_function_deltas(self):
        def counts(poll, wake):
            return profile.self_counts(f'''Ir file:function
21,000 PROGRAM TOTALS
{poll:,} src/conn.rs:Conn::poll [server]
{wake:,} src/task.rs:Task::wake [server]
17 src/task.rs:Task::wake [helper]
''')

        self.assertEqual(counts(1024, 7), {'Conn::poll': 1024, 'Task::wake': 24})
        with self.assertRaisesRegex(ValueError, 'no exclusive'):
            profile.self_counts('21,000 PROGRAM TOTALS')

        samples = [[counts(poll * n, wake * n) for n in profile.SAMPLES]
                   for poll, wake in ((16, 3), (4, 2), (8, 2))]
        del samples[1][0]['Task::wake']  # A function may not appear in every sample.
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / 'functions.tsv'
            profile.write_deltas(out, samples)
            with out.open() as stream:
                poll, wake = csv.DictReader(stream, delimiter='\t')
        self.assertEqual(poll['name'], 'Conn::poll')
        self.assertEqual(float(poll['candidate_minus_present_late']), -12)
        self.assertEqual(float(poll['candidate_minus_hyper_late']), -4)
        self.assertEqual(wake['name'], 'Task::wake')
        self.assertEqual(float(wake['candidate_late']), 2)
        self.assertGreater(float(wake['candidate_early']), 4)

    def test_syscall_summary_counts_calls_including_errors(self):
        data = '''% time     seconds  usecs/call     calls    errors syscall
------ ----------- ----------- --------- --------- ----------------
 59.13    0.001234           2       512           writev
 40.87    0.000853           2       481        19 sendto
------ ----------- ----------- --------- --------- ----------------
100.00    0.002087           2       993        19 total
'''
        self.assertEqual(profile.syscall_counts(data), {'writev': 512, 'sendto': 481})
        with self.assertRaisesRegex(ValueError, 'no syscall counts'):
            profile.syscall_counts('strace unavailable')

    def test_wire_fixtures(self):
        for n in (1, 10, 30):
            request, body = h1.fixture(f'get{n}')
            self.assertEqual(request.count(b': '), n)
            self.assertEqual(body, b'')
        self.assertEqual(len(h1.fixture('post1k')[0].split(b'\r\n\r\n')[1]), 1024)
        self.assertEqual(len(h1.fixture('reply1k')[1]), 1024)
        status = b'HTTP/1.1 200 OK\r\n'
        length = b'content-length: 1\r\n'
        date = b'Date: Sun, 06 Nov 1994 08:49:37 GMT\r\n'
        for fields in (date + length, length + date):
            h1.read_reply(io.BytesIO(status + fields + b'\r\nd'), b'd', length)
        for reply in (status + date + date + b'\r\nd', status + length + date + b'\r\nu',
                      status + length + date + b'X: no\r\n\r\nd'):
            with self.assertRaises(ValueError):
                h1.read_reply(io.BytesIO(reply), b'd', length)

    def test_exclusive_counts(self):
        text = '''events: Ir
fn=a::h0123456789abcdef
1 12
cfn=b
calls=1 0
2 5
fn=b
0 5
totals: 17
'''
        self.assertEqual(exclusive(text.splitlines()), {'a': 12, 'b': 5})
        with self.assertRaisesRegex(ValueError, 'do not reconcile'):
            exclusive(text.replace('totals: 17', 'totals: 18').splitlines())

    def samples(self, path, fault=None, cases=h1.CASES, seed=0):
        """The fault is (kind, hosts): the first hosts of one ARM64 cell have it."""
        kind, faulty = fault or (None, 0)
        with path.open('w') as stream:
            writer = csv.writer(stream)
            writer.writerow(h1.FIELDS)
            for arch, case in itertools.product(h1.ARCHES, cases):
                for host, turn, arm in itertools.product(range(1, h1.hosts(case) + 1), range(h1.ROUNDS), h1.ARMS):
                    requests, cpu, p99, peer_cpu = 2000, 100, 200, .4
                    if (arch, case) == ('aarch64', 'reply1k-paced') and host <= faulty:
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
                            requests = 1900
                        if kind == 'two-rounds' and turn < 2 or kind == 'peer' and turn < 3:
                            peer_cpu = .8
                    writer.writerow((arch, host, case, turn, arm, 6000 + seed, requests, cpu, p99, peer_cpu, 10))

    def decide(self, *faults, cases=h1.CASES):
        with tempfile.TemporaryDirectory() as tmp:
            paths = [Path(tmp) / f'{i}.csv' for i in range(len(faults))]
            for i, (path, fault) in enumerate(zip(paths, faults, strict=True)):
                self.samples(path, fault, cases, i)
            with redirect_stdout(io.StringIO()) as text:
                return h1.judge(paths, cases), text.getvalue()

    def test_verdict_per_cell(self):
        for cases in (h1.CASES, h1.H2_CASES, ('get1-window',)):
            code, text = self.decide(None, cases=cases)
            self.assertEqual(code, 0)
            self.assertIn(f'verdict: {3 * len(cases)} pass, 0 miss, 0 undecided', text)
        cell = 'reply1k-paced cpu_ns_request aarch64,'
        host = 'aarch64/1.1/reply1k-paced'
        for fault, code, lines in [
            # The median over the 25 hosts decides, but one host may not lose more than its cap.
            (('loss', 12), 0, [f'pass: {cell} 25 hosts, candidate/present 1.000 (1.000 to 1.040)']),
            (('loss', 13), 1, [f'miss: {cell} 25 hosts, candidate/present 1.040']),
            (('big-loss', 1), 1, [f'miss: {cell}', f'verdict: {3 * len(h1.CASES) - 1} pass, 1 miss']),
            (('stall', 12), 0, []),
            (('stall', 13), 1, ['miss: reply1k-paced p99_ns']),
            # Half of the offset of one control build stays in the ratio.
            (('one-build', 12), 0, [f'pass: {cell}', 'present2/present 1.000 (1.000 to 1.080)']),
            (('two-rounds', 25), 0, [f'{host} 8 of 10 rounds valid']),
            (('peer', 2), 0, [f'{host} 7 of 10 rounds valid', f'pass: {cell} 23 hosts']),
            (('peer', 3), 2, [f'undecided: {cell} 22 hosts', '3 undecided', 'repeat: reply1k-paced\n']),
            (('missing', 3), 2, [f'{host} 0 of 10 rounds valid', 'present2=10']),
            (('missing', 25), 2, [f'undecided: {cell} no host']),
            (('slow-host', 3), 2, ['3 undecided']),
            # A candidate that did not serve the load has failed.
            (('overload', 13), 1, ['miss: reply1k-paced requests_s']),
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
            self.samples(repeat, cases=('reply1k-paced',))
            with redirect_stdout(io.StringIO()) as text:
                self.assertEqual(h1.judge([first, repeat]), 0)
            self.assertIn('pass: reply1k-paced cpu_ns_request aarch64, 47 hosts', text.getvalue())
            with self.assertRaisesRegex(ValueError, 'same samples twice'):
                h1.judge([first, first])
            # Later hosts have nothing to measure in a repeat without a paced cell.
            empty = [Path(tmp) / f'empty-{i}.csv' for i in range(2)]
            for path in empty:
                path.write_text(','.join(h1.FIELDS) + '\n')
            with redirect_stdout(io.StringIO()):
                self.assertEqual(h1.judge([first, repeat, *empty]), 0)

    def test_late_start_costs_one_sample(self):
        late = [('get1-window', 3, 'present2')]
        calls = iter(itertools.product(h1.CASES, range(h1.ROUNDS), h1.ARMS))

        def sample(bins, arm, case, *_):
            turn = next(calls)[1]
            if (case, turn, arm) in late:
                raise h1.LateStart
            return (1, 2, 3, 4, 5, 6)

        args = SimpleNamespace(smoke=False, h2=False, host=1, cases=h1.CASES, **{arm: Path(arm) for arm in h1.ARMS})
        with (patch.object(h1, 'sample', sample), patch.dict(h1.os.environ, GITHUB_ACTIONS='true'),
              patch.object(h1.os, 'sched_getaffinity', lambda _: range(4), create=True),
              redirect_stdout(io.StringIO()) as text, redirect_stderr(io.StringIO()) as errors):
            h1.measure(args)
        self.assertEqual(len(text.getvalue().splitlines()), 1 + len(h1.CASES) * h1.ROUNDS * len(h1.ARMS) - 1)
        self.assertIn('get1-window/3/present2', errors.getvalue())

    def test_peer_limits(self):
        row = {'peer_cpu_fraction': .4, 'launch_p99_ns': 10, 'requests_s': 2000}
        for case, arm, change, over in [
            ('get1-window', 'candidate', {'launch_p99_ns': 600_000}, False),
            ('get1-paced', 'candidate', {'launch_p99_ns': 600_000}, True),
            ('get1-paced', 'candidate', {'requests_s': 1900}, False),
            ('get1-paced', 'present2', {'requests_s': 1900}, True),
            ('get1-window', 'candidate2', {'peer_cpu_fraction': .8}, True),
        ]:
            self.assertEqual(h1.over_limit(case, arm, row | change), over)


if __name__ == '__main__':
    unittest.main()
