import runpy
from pathlib import Path
import unittest

LSE = runpy.run_path(str(Path(__file__).with_name('lse-receipt.py')))


class LseReceipt(unittest.TestCase):
    def test_reads_the_byte_checked_by_the_branch(self):
        self.assertEqual(LSE['flag_address']([
            'bti c', 'adrp x8, 0x762000 <cache>', 'ldrb w8, [x8, #2164]', 'cbz w8, 0x65ba44',
        ]), 0x762000 + 2164)
        with self.assertRaises(ValueError):
            LSE['flag_address'](['adrp x8, 0x762000', 'ldrb w8, [x8]', 'cbz w16, 0x65ba44'])

    def test_refuses_a_mismatched_pair(self):
        LSE['require_match'](['on', 'on'])
        for states in (['on', 'off'], ['off', 'no-probed-helpers'], []):
            with self.assertRaises(ValueError):
                LSE['require_match'](states)


if __name__ == '__main__':
    unittest.main()
