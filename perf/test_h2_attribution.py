import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from h2_attribution import MIB, PREFACE, attributes, endpoint, frames, points


class AttributionTest(unittest.TestCase):
    def test_wire_counts_even_when_one_segment_contains_multiple_frames(self):
        def frame(kind, stream, payload):
            return len(payload).to_bytes(3, 'big') + bytes([kind, 0]) + stream.to_bytes(4, 'big') + payload

        up = PREFACE + frame(0, 3, bytes(1 << 14)) * 64
        down = frame(4, 0, bytes(12)) + frame(8, 0, MIB.to_bytes(4, 'big')) + frame(8, 3, b'\0\0\x80\0')
        result = frames({'in': up, 'out': down}, 1)
        self.assertIn(('out', 4, 12, 1), result['frames_by_direction_type_size'])
        self.assertIn(('in', 0, 16384, 64), result['frames_by_direction_type_size'])
        self.assertEqual(result['grant_bytes'], [('out', 'connection', MIB), ('out', 'stream', 32768)])
        with self.assertRaises(ValueError):
            frames({'in': up[:-1], 'out': down}, 1)

    def test_separate_successful_receives_from_empty_polls(self):
        with TemporaryDirectory() as tmp:
            trace = Path(tmp) / 'reads.2'
            trace.write_text(r'recvfrom(5<TCP:[127.0.0.1:80->127.0.0.1:1234]>, "\x61\x62", 1024, 0) = 2' + '\n'
                             'recvfrom(5<TCP:[127.0.0.1:80->127.0.0.1:1234]>, ""..., 1024, 0) = -1 EAGAIN (Resource temporarily unavailable)\n'
                             r'writev(5<TCP:[127.0.0.1:80->127.0.0.1:1234]>, [{iov_base="\x63", iov_len=1}, {iov_base="\x64\x65", iov_len=2}], 2) = 2' + '\n'
                             'read(2, ""..., 4) = 4\n')
            row, wire = endpoint([trace], 80, capture=True)
            self.assertEqual((row['calls'], row['positive'], row['positive_bytes']), (2, 1, 2))
            self.assertEqual(wire, {'in': b'ab', 'out': b'cd'})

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
