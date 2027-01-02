"""The inventory follows an access through edits around it, and fails when the access itself changes."""
import os
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).parent / "checkers"))
import atomics  # noqa: E402
import genmc  # noqa: E402
import genmc_sites  # noqa: E402
import herd  # noqa: E402

SOURCE = """fn wake(&self) {
    self.0.fetch_add(1, Relaxed); // .load(Relaxed)
    self.0.fetch_add(1, Relaxed);
}
macro_rules! take { ($cell:expr) => { $cell.0.swap(A | B, AcqRel) }; }
"""
ROWS = r"""| ritsu/a.rs | wake | `self.0.fetch_add(1, Relaxed)` | Relaxed | 2 | GenMC test Usize +handoff | Counted. |
| ritsu/a.rs | take! | `cell.0.swap(A \| B, AcqRel)` | AcqRel | 1 | Loom take | Exchange. |
"""


class Inventory(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(folder.name)
        Path("docs").mkdir()
        for crate in ("ritsu", "ritsu-core-proto"):
            Path("crates", crate, "src").mkdir(parents=True)

    def check(self, source=SOURCE, rows=ROWS):
        Path("crates/ritsu/src/a.rs").write_text(source)
        atomics.DOC.write_text(rows)
        return atomics.check()

    def test_edits_around_an_access(self):
        self.assertEqual(self.check(), {("Usize", "fetch_add", "Relaxed"): 2})
        self.check("// moved\n\nfn other() {}\n" + SOURCE.replace("(1, Relaxed)", "(\n    1,\n    Relaxed,\n)"))
        self.check(rows="".join(reversed(ROWS.splitlines(True))))

    def test_a_changed_access(self):
        for before, after in [
            ("fetch_add(1, Relaxed); //", "fetch_add(2, Relaxed); //"),
            ("fetch_add(1, Relaxed); //", "fetch_add(1, SeqCst); //"),
            ("fetch_add(1, Relaxed); //", "fetch_sub(1, Relaxed); //"),
            ("    self.0.fetch_add(1, Relaxed); //", "    //"),
            ("}\nmacro", "    self.0.load(Acquire);\n}\nmacro"),
            ("}\nmacro", "    self.0.fetch_add(1, Relaxed);\n}\nmacro"),
            ("fn wake", "fn call"),
            ("take {", "put {"),
        ]:
            self.assertEqual(SOURCE.count(before), 1, before)
            with self.subTest(after), self.assertRaisesRegex(SystemExit, "in the source at line"):
                self.check(SOURCE.replace(before, after))
        with self.assertRaisesRegex(SystemExit, "Malformed"):
            self.check(rows=ROWS.replace("| 2 |", "| |"))


class HerdExtraction(unittest.TestCase):
    def test_production_sites_resolve(self):
        self.assertIn("promoted", {case[0] for case in herd.cases()})


class GenmcExtraction(unittest.TestCase):
    def test_moving_core_controls_resolve(self):
        for name in ("park", "seat"):
            with self.subTest(name), tempfile.TemporaryDirectory() as folder:
                source, old, _, _ = genmc.prepare(name, Path(folder))
                self.assertEqual(source.read_text().count(old), 1)

    def test_site_controls_resolve(self):
        for name, source, old, _, _ in genmc_sites.sites():
            with self.subTest(name):
                self.assertEqual(source.count(old), 1)


if __name__ == "__main__":
    unittest.main()
