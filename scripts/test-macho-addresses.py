"""A linked address may move, but the target and arithmetic must still match."""
from pathlib import Path
import runpy
import unittest

normalize = runpy.run_path(str(Path(__file__).with_name('macho-addresses.py')))['normalize']


class Addresses(unittest.TestCase):
    def disassembly(self, offset, base, between=''):
        listing = f'100: adrp x8, 0x1000\n{between}108: add x9, x8, #{offset:#x}\n'
        return normalize(listing.splitlines(True), lambda target: f'const+{target - base}')

    def test_only_the_address_moves(self):
        first = self.disassembly(16, 4096)
        self.assertEqual(first, self.disassembly(32, 4112))
        self.assertNotEqual(first, self.disassembly(32, 4096))

    def test_an_overwritten_base_does_not_mask_a_constant(self):
        for instruction in ('mov w8, w3', 'bl 0x200'):
            between = f'104: {instruction}\n'
            self.assertNotEqual(self.disassembly(16, 4096, between),
                                self.disassembly(32, 4112, between))


if __name__ == '__main__':
    unittest.main()
