import csv
import io
import itertools
from contextlib import redirect_stdout
from pathlib import Path
import tempfile
import unittest

import http1_profile as profile
import http1_screen as h1
from h2_count import exclusive


class Screen(unittest.TestCase):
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

    def decide(self, fault=None, cases=h1.CASES):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'samples.csv'
            with path.open('w') as stream:
                writer = csv.writer(stream)
                writer.writerow(h1.FIELDS)
                for arch, host, case, turn, arm in itertools.product(
                    ('x86_64', 'aarch64'), ('1', '2', '3'), cases, range(h1.ROUNDS), h1.ARMS
                ):
                    cpu = 90 if arm == 'candidate' and case == 'get1-window' else 100
                    if (arch, host, case) == ('aarch64', '3', 'reply1k-paced'):
                        if fault == 'missing' and arm == 'main':
                            continue
                        if fault == 'duplicate' and arm == 'duplicate':
                            cpu = 104
                        if fault == 'regression' and arm == 'candidate':
                            cpu = 104
                    peer_cpu = .8 if fault == 'peer' and arm == 'hyper' else .4
                    writer.writerow((arch, host, case, turn, arm, 6000, 2000, cpu, 200, peer_cpu, 10))
            with redirect_stdout(io.StringIO()):
                return h1.judge([path], cases)

    def test_paired_verdict(self):
        self.assertEqual(self.decide(), 0)
        self.assertEqual(self.decide(cases=h1.H2_CASES), 0)
        self.assertEqual(self.decide('regression'), 1)
        for fault, message in [('missing', 'incomplete'), ('duplicate', 'duplicate drift'), ('peer', 'peer could not drive')]:
            with self.subTest(fault=fault), self.assertRaisesRegex(ValueError, message):
                self.decide(fault)


if __name__ == '__main__':
    unittest.main()
