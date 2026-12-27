"""Check that a control changes code and never the contract beside it."""
from pathlib import Path
import runpy
import unittest

mutate = runpy.run_path(str(Path(__file__).with_name("mutate.py")))["mutate"]
SOURCE = """
#[cfg_attr(verus_only, verus_spec(out => ensures out == (n == 0), [n == 0][0]))]
pub fn empty(n: usize) -> bool {
    #[cfg_attr(verus_only, verus_spec(invariant i <= n))]
    while i < n {
        #[cfg(verus_only)]
        proof! { assert(i < n); }
        i += 1;
    }
    n == 0
}
"""


class Mutate(unittest.TestCase):
    def test_contracts_stay(self):
        broken = mutate(SOURCE, "n == 0", "n == 1")
        self.assertEqual(broken, SOURCE.replace("    n == 0\n", "    n == 1\n"))
        self.assertIn("while i <= n {", mutate(SOURCE, "i < n", "i <= n"))

    def test_only_one_site(self):
        for old in ("absent", "i <= n", "n"):
            with self.assertRaises(ValueError):
                mutate(SOURCE, old, "x")


if __name__ == "__main__":
    unittest.main()
