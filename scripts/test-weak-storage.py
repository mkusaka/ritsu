"""Regression tests for the parallel weak storage runner."""
import contextlib
import io
import os
import subprocess
import tempfile
from pathlib import Path
import unittest
from unittest.mock import patch

import weak_storage as runner


class Storage(unittest.TestCase):
    def test_source(self):
        source = runner.SOURCE.read_text()
        cases = runner.cases(source)
        self.assertEqual(source.count("IRC11_VERUS"),
                         sum(body.count("IRC11_VERUS") + 1 for _, body in cases))
        for _, body in cases:
            subprocess.run(["bash", "-n", "-c", body], check=True)

    def test_format_changes_fail_closed(self):
        guard = runner.GUARD
        for source in ("", guard, guard + "\nfi", 'echo "$IRC11_VERUS"',
                       guard + '\n    "$IRC11_VERUS"\nelse\nfi'):
            with self.assertRaises(ValueError):
                runner.cases(source)

    def test_every_case_runs_despite_failure(self):
        with tempfile.TemporaryDirectory() as path, patch.object(runner, "ROOT", Path(path)):
            (runner.ROOT / ".tools").mkdir()
            for sub in ("src", "proofs", "irc11"):
                (runner.ROOT / "crates/verus-memory" / sub).mkdir(parents=True)
            for fail in (-1, 0, 1, 2):
                groups = [(i, f'test ! -e "$tmp/seen"; touch "$tmp/seen"; echo {i} >> seen; test {i} != {fail}')
                          for i in range(3)]
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(runner.check(groups, 2), int(fail >= 0))
                seen = runner.ROOT / "seen"
                self.assertEqual(sorted(seen.read_text().splitlines()), ["0", "1", "2"])
                seen.unlink()
                self.assertEqual(os.listdir(runner.ROOT / ".tools"), [])


if __name__ == "__main__":
    unittest.main()
