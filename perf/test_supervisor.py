import unittest
from pathlib import Path
import tempfile

from supervisor_report import paired, rescue
from supervisor_trial import batch, REAP


class SupervisorTests(unittest.TestCase):
    def test_one_slow_client_excludes_its_peers_not_just_its_own_row(self):
        rows = [dict(arm=a, label=l, round=n, reuse=False, valid=not (a == 'tokio' and l == 'A' and n < 2),
                     requests=1000, accepted=1000, replied_connections=1000, errors=0,
                     cpu_ns_per_request=10 + n + (1000 if a == 'batch' else 0), p99_ns=100 + n)
                for a in ('present', 'candidate', 'tokio', 'batch') for l in 'AB' for n in range(5)]
        result = paired(rows, 'batch', False)
        self.assertEqual(result['common']['A'], [2, 3, 4])
        self.assertEqual(result['cpu']['labels']['present'], [13, 12])
        self.assertEqual(result['cpu']['delta_us']['candidate'], 1)
        rows[2]['valid'] = False
        self.assertNotIn('cpu', paired(rows, 'batch', False))
        rows[2]['errors'] = 1
        with self.assertRaises(ValueError):
            paired(rows, 'batch', False)

    def test_rescue_uses_the_198th_of_200_turns_and_requires_the_plant(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            (path / 'pump-200.txt').write_text('11000 1\n5000 0\n' + '2000 1\n' * 198)
            plant = path / 'pump-40.txt'
            plant.write_text('50000 0\n' * 40)
            self.assertEqual(rescue(path), dict(first_us=11000, later_max_us=5000, p99_us=2000,
                                                peers=199, plant_median_us=50000, plant_peers=0))
            plant.write_text('50000 0\n')
            with self.assertRaises(ValueError):
                rescue(path)

    def test_batch_does_not_defer_the_forced_cut(self):
        source = Path(__file__).resolve().parents[1] / 'crates/ritsu-http/src/serve.rs'
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'serve.rs'
            path.write_text(source.read_text())
            batch(path)
            normal, force = path.read_text().split('handlers.seal();')
            self.assertIn('config.max_connections.min(32)', normal)
            self.assertIn(REAP + '\n        report.aborted = tasks.len();', force)


if __name__ == '__main__':
    unittest.main()
