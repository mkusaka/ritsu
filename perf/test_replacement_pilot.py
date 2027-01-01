"""The pilot must not turn unavailable software counters into zero."""
import unittest

from defaults import Failure
from replacement_pilot import stat_counts


class PerfStat(unittest.TestCase):
    def test_read_only_completed_software_counts(self):
        found = stat_counts('# started\n1042,,context-switches,1,100.00,,\n0,,cpu-migrations,1,100.00,,\n')
        self.assertEqual(found, {'context-switches': 1042, 'cpu-migrations': 0})

    def test_reject_unsupported_counter(self):
        with self.assertRaisesRegex(Failure, 'both software counters'):
            stat_counts('<not supported>,,context-switches,0,0.00,,\n0,,cpu-migrations,1,100.00,,\n')


if __name__ == '__main__':
    unittest.main()
