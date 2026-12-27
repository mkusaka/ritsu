"""Check that a failing proof cannot be hidden by other successful workers."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


class Runner(unittest.TestCase):
    def test_all_exit_codes(self):
        runner = Path(__file__).with_name("run-proofs.py")
        with tempfile.TemporaryDirectory() as tmp:
            roots = [Path(tmp) / f"root {index}.rs" for index in range(3)]
            for failing in (None, 0, 1, 2):
                for index, root in enumerate(roots):
                    root.write_text(f"print('proof-{index}')\nraise SystemExit({int(failing == index)})\n")
                result = subprocess.run(
                    [sys.executable, runner, *roots], text=True, capture_output=True,
                    env=dict(os.environ, VERUS=sys.executable, RITSU_PROOF_JOBS="2"),
                )
                self.assertEqual(result.returncode, int(failing is not None), result.stderr)
                for index in range(3):
                    self.assertEqual(result.stdout.count(f"proof-{index}"), 1)
                if failing is not None:
                    self.assertIn(str(roots[failing]), result.stderr)


if __name__ == "__main__":
    unittest.main()
