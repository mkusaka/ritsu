"""Exercise the Linux accounting path without a local timing run."""
import itertools
import json
from pathlib import Path
import tempfile
import unittest

from gatecensus import ARMS, HeldGrowth, LiveGrowth, check_live, check_rss, os_counts, summary


BODY = 8 << 20


class Census(unittest.TestCase):
    def test_os_snapshot_counts_rss_and_only_socket_descriptors(self):
        with tempfile.TemporaryDirectory() as tmp:
            proc = Path(tmp)
            (proc / 'smaps_rollup').write_text('rollup\nRss:  1024 kB\nPss: 19 kB\n')
            (proc / 'fd').mkdir()
            (proc / 'fd/0').symlink_to('pipe:[871]')
            (proc / 'fd/1').symlink_to('socket:[872]')
            self.assertEqual(os_counts(proc), dict(rss_bytes=1 << 20, descriptors=2, sockets=1))

    def test_logged_plateaus_pass_as_free_pages_and_fail_as_held_ones(self):
        # All seven series of x64 run 52874169765 (three present, three candidate, one Tokio) and two of
        # ARM64 run 52874219376. Those runs did not read the allocator, so the free bytes are inferred:
        # the whole 8 MiB bodies in each step.
        for rss in ([6_332_416, 23_126_016, 23_126_016, 23_126_016, 23_126_016, 23_126_016],
                    [6_524_928, 23_314_432, 23_314_432, 23_314_432, 23_314_432, 23_314_432],
                    [6_500_352, 23_289_856, 23_289_856, 23_289_856, 23_289_856, 23_289_856],
                    [6_889_472, 23_715_840, 23_719_936, 23_728_128, 23_736_320, 32_124_928],
                    [6_729_728, 23_515_136, 31_907_840, 31_928_320, 31_928_320, 31_928_320],
                    [6_320_128, 23_121_920, 23_126_016, 31_526_912, 31_526_912, 31_526_912],
                    [6_066_176, 22_855_680, 31_244_288, 39_628_800, 39_628_800, 39_628_800],
                    [5_369_856, 22_147_072, 30_539_776, 30_580_736, 30_580_736, 30_580_736],
                    [5_464_064, 22_265_856, 22_265_856, 22_265_856, 30_629_888, 30_633_984]):
            with self.subTest(rss=rss):
                check_rss('server', rss, [(r - rss[0]) // BODY * BODY for r in rss])
                with self.assertRaises(HeldGrowth):
                    check_rss('server', rss, [0] * 6)

    def test_drains_with_allocator_readings_pass(self):
        # Native ARM64 container, glibc 2.41: Tokio still steps at drain 4, the candidate gives pages back.
        for rss, free in (([4_919_296, 21_700_608, 30_064_640, 38_457_344, 38_457_344, 38_469_632],
                           [513_328, 17_195_504, 25_532_944, 33_925_344, 33_925_488, 33_937_088]),
                          ([5_447_680, 22_233_088, 5_586_944, 22_220_800, 30_433_280, 30_433_280],
                           [653_760, 17_393_968, 745_920, 17_380_096, 25_766_848, 25_766_896])):
            check_rss('server', rss, free)

    def test_a_plateau_reached_at_the_last_drains_and_a_single_spike_pass(self):
        for free in ([0, 2, 2, 2, 3, 4], [0, 0, 0, 0, 0, 4]):
            check_rss('server', [6_000_000 + n * BODY for n in free], [n * BODY for n in free])
        check_rss('server', [0, 0, 0, 0, 0, 2 << 20], [0] * 6)

    def test_sustained_rss_growth_fails_without_live_growth(self):
        with self.assertRaisesRegex(HeldGrowth, 'stayed more than 1 MiB'):
            check_rss('server', [0, 0, 300_000, 800_000, 1_200_000, 1_600_000], [0] * 6)

    def test_a_held_step_every_few_drains_fails_at_any_phase_and_under_any_retention(self):
        for period in range(1, 5):
            for start in range(1, period + 1):
                held = [sum(d >= start and (d - start) % period == 0 for d in range(1, n + 1)) for n in range(6)]
                for free in ([0] * 6, [0, 2, 3, 3, 4, 4], [0, 0, 0, 0, 0, 4]):
                    with self.subTest(held=held, free=free), self.assertRaises(HeldGrowth):
                        check_rss('server', [(h + f) * BODY for h, f in zip(held, free)], [f * BODY for f in free])

    def test_overload_summary_reports_free_page_peaks(self):
        with tempfile.TemporaryDirectory() as tmp:
            raw = Path(tmp) / 'overload.jsonl'
            with raw.open('w') as out:
                for n, arm, rnd, cycle in itertools.product((12, 20, 100), ARMS, (1, 2, 3), (1, 2)):
                    tags = dict(n=n, arm=arm, round=rnd, cycle=cycle)
                    print(json.dumps(dict(tags, phase='recovery', recovery_seconds=n)), file=out)
                    print(json.dumps(dict(tags, phase='cycle-end', free_bytes=ARMS.index(arm) + 10 * rnd * cycle)),
                          file=out)
            result = summary(raw, 'overload', 3)
            self.assertEqual(len(result), 9)
            for row in result:
                arm = ARMS.index(row['arm'])
                self.assertEqual((row['recovery_median_s'], row['free_peak_median_bytes'], row['free_peak_max_bytes']),
                                 (row['offered'], arm + 40, arm + 60))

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
