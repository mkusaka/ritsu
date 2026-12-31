import csv
import io
import itertools
from contextlib import redirect_stdout
from pathlib import Path
import tempfile
import unittest

import http1_screen as h1
from h2_count import exclusive


class Screen(unittest.TestCase):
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
