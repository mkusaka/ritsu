"""Exercise the Linux accounting path without a local timing run."""
import itertools
import json
from pathlib import Path
import tempfile
import unittest

from gatecensus import ARMS, LiveGrowth, check_live, check_rss, os_counts, summary


class Census(unittest.TestCase):
    def test_os_snapshot_counts_rss_and_only_socket_descriptors(self):
        with tempfile.TemporaryDirectory() as tmp:
            proc = Path(tmp)
            (proc / 'smaps_rollup').write_text('rollup\nRss:  1024 kB\nPss: 19 kB\n')
            (proc / 'fd').mkdir()
            (proc / 'fd/0').symlink_to('pipe:[871]')
            (proc / 'fd/1').symlink_to('socket:[872]')
            self.assertEqual(os_counts(proc), dict(rss_bytes=1 << 20, descriptors=2, sockets=1))

    def test_overload_warmup_retention_and_single_rss_spike_pass(self):
        low, retained = 5_140_480, 21_929_984
        check_rss([low, retained, retained, retained, retained, retained])
        check_rss([low, retained, retained, retained, retained, retained + (2 << 20)])

    def test_sustained_rss_growth_fails_without_live_growth(self):
        with self.assertRaisesRegex(RuntimeError, 'RSS stayed more than 1 MiB'):
            check_rss([0, 0, 300_000, 800_000, 1_200_000, 1_600_000])

    def test_live_growth_catches_a_small_leak_in_either_process(self):
        first = dict(heap_bytes=27_496, client_heap_bytes=50_000)
        check_live(first, first)
        for key in first:
            with self.subTest(key=key), self.assertRaisesRegex(LiveGrowth, key):
                check_live(first, {**first, key: first[key] + 16_384})

    def test_memory_slopes_pair_each_round_and_cycle(self):
        with tempfile.TemporaryDirectory() as tmp:
            raw = Path(tmp) / 'memory.jsonl'
            with raw.open('w') as out:
                for r, cycle, phase, arm, n in itertools.product(
                        (1, 2), (1, 2), ('idle', 'warm'), ARMS, (0, 1000, 5000)):
                    offset = r * cycle * 100_000
                    cost = ARMS.index(arm) + (1 if phase == 'idle' else 5)
                    print(json.dumps(dict(protocol='h1', workers=2, round=r, cycle=cycle, phase=phase,
                                          arm=arm, n=n, rss_bytes=offset + cost * n,
                                          heap_bytes=2 * offset + 2 * cost * n)), file=out)
            result = summary(raw, 'memory', 2)
            self.assertEqual(len(result), 12)
            for row in result:
                cost = ARMS.index(row['arm']) + (1 if row['phase'] == 'idle' else 5)
                self.assertEqual(row['rss_bytes_per_connection_median'], cost)
                self.assertEqual(row['heap_bytes_per_connection_median'], 2 * cost)


if __name__ == '__main__':
    unittest.main()
