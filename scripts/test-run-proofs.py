"""Check that a failing proof cannot be hidden by other successful workers."""
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest


class Runner(unittest.TestCase):
    def test_generated_clients_start_early(self):
        module = runpy.run_path(str(Path(__file__).with_name("run-proofs.py")))
        base = Path("crates/ritsu/proofs")
        paths = [base / "abort.rs", base / "process.rs", Path("other/vacancy.rs"),
                 base / "shutdown.rs", base / "vacancy.rs", base / "worker.rs"]
        self.assertEqual(module["schedule"](paths, 1), paths)
        self.assertEqual(module["schedule"](paths, 2), [paths[i] for i in (1, 3, 4, 0, 2, 5)])
        self.assertEqual(module["command"](paths[4]), [sys.executable, "scripts/vacancy-proof.py"])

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
