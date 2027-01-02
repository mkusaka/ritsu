"""The pilot must not turn unavailable software counters into zero."""
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from defaults import Failure
from replacement_pilot import collect, stat_counts


class PerfStat(unittest.TestCase):
    def test_read_only_completed_software_counts(self):
        found = stat_counts('# started\n1042,,context-switches,1,100.00,,\n0,,cpu-migrations,1,100.00,,\n')
        self.assertEqual(found, {'context-switches': 1042, 'cpu-migrations': 0})

    def test_reject_unsupported_counter(self):
        with self.assertRaisesRegex(Failure, 'both software counters'):
            stat_counts('<not supported>,,context-switches,0,0.00,,\n0,,cpu-migrations,1,100.00,,\n')


class HelpPlacement(unittest.TestCase):
    def test_only_server_cpus_go_to_each_help_probe(self):
        with tempfile.TemporaryDirectory() as path, \
             patch('replacement_pilot.b.rescue_probe', return_value={'p99_us': 900}) as rescue, \
             patch('swap_checks.help_sample', return_value={'lost': 0, 'held_p99_us': 600}) as held:
            out = Path(path)
            self.assertFalse(collect(out, out, ([0, 2], [1, 3]), 1, 'help'))
            self.assertEqual([call.args[2] for call in rescue.call_args_list], [[0, 2]] * 4)
            self.assertEqual([call.args[2] for call in held.call_args_list], [[0]] * 2)
            self.assertEqual((out / 'samples.csv').read_text().count('held_p99_us'), 2)


if __name__ == '__main__':
    unittest.main()
