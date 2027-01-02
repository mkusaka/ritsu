"""Regression corpus for the source lints. Never execute the planted faults."""
from pathlib import Path
import re
import runpy
import unittest

ROOT = Path(__file__).resolve().parent
LINT = runpy.run_path(str(ROOT / 'defect-lints.py'))['diagnostics']


class DefectLints(unittest.TestCase):
    def test_report_only_marked_sites(self):
        fixture = ROOT / 'fixtures/defect-lints.rs'
        expected = [(number, match[1])
                    for number, line in enumerate(fixture.read_text().splitlines(), 1)
                    if (match := re.search(r'// (guarded-waker|interrupted-success)$', line))]
        hits = list(LINT(fixture))
        self.assertGreaterEqual(len(expected), 5)
        self.assertEqual(expected, [(line, rule) for line, rule, _ in hits])
        for _, rule, message in hits:
            self.assertIn({'guarded-waker': 'after unlocking', 'interrupted-success': 'propagate'}[rule],
                          message)


if __name__ == '__main__':
    unittest.main()
