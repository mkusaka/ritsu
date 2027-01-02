import unittest
from pathlib import Path
import tempfile

from supervisor_report import paired
from supervisor_trial import batch, REAP


class SupervisorTests(unittest.TestCase):
    def test_one_slow_client_excludes_its_peers_not_just_its_own_row(self):
        rows = [dict(arm=a, label=l, round=n, reuse=False, valid=not (a == 'tokio' and l == 'A' and n < 2),
                     requests=1000, accepted=1000, replied_connections=1000, errors=0,
                     cpu_ns_per_request=10 + n, p99_ns=100 + n)
                for a in ('present', 'candidate', 'tokio', 'batch') for l in 'AB' for n in range(5)]
        result = paired(rows, 'batch', False)
        self.assertEqual(result['common']['A'], [2, 3, 4])
        self.assertEqual(result['cpu']['labels']['present'], [13, 12])
        rows[2]['valid'] = False
        self.assertNotIn('cpu', paired(rows, 'batch', False))
        rows[2]['errors'] = 1
        with self.assertRaises(ValueError):
            paired(rows, 'batch', False)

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
