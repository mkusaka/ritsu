import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from h2_attribution import attributes, endpoint_reads, frames, points


class AttributionTest(unittest.TestCase):
    def test_wire_counts_even_when_one_segment_contains_multiple_frames(self):
        counts, grants = frames('80\t4,8,8\t12,4,4\t0,0,3\t1048576,32768\n'
                                '9000\t0,0\t16384,7\t3,3\t\n', 80)
        self.assertEqual(counts['out', 4, 12], 1)
        self.assertEqual(counts['in', 0, 7], 1)
        self.assertEqual(grants, {('out', 'connection'): 1048576, ('out', 'stream'): 32768})
        with self.assertRaises(ValueError):
            frames('80\t4,8\t12\t0,0\t123\n', 80)

    def test_separate_successful_receives_from_empty_polls(self):
        with TemporaryDirectory() as tmp:
            trace = Path(tmp) / 'reads.2'
            trace.write_text('recvfrom(5<TCP:[127.0.0.1:80->127.0.0.1:1234]>, ""..., 1024, 0) = 225\n'
                             'recvfrom(5<TCP:[127.0.0.1:80->127.0.0.1:1234]>, ""..., 1024, 0) = -1 EAGAIN (Resource temporarily unavailable)\n'
                             'read(2, ""..., 4) = 4\n')
            row = endpoint_reads([trace], 80)
            self.assertEqual((row['calls'], row['positive'], row['positive_bytes']), (2, 1, 225))

    def test_retained_site_diff_ignores_load_addresses(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / 'heap.json'
            path.write_text(json.dumps({'ftbl': ['0x42: foo'], 'pps': [{'fs': [0], 'eb': 1024, 'ebk': 2}]}))
            a = points(path)
            path.write_text(json.dumps({'ftbl': ['0x99: foo'], 'pps': [{'fs': [0], 'eb': 2048, 'ebk': 4}]}))
            self.assertEqual(attributes(a, points(path), 'eb', 'ebk', 2),
                             [dict(bytes=512, blocks=1, avg_size=512, stack=('foo',))])


if __name__ == '__main__':
    unittest.main()
