"""Check that the decision log check accepts a good log and names each fault."""
from pathlib import Path
import runpy
import tempfile
import unittest

check = runpy.run_path(str(Path(__file__).with_name("decisions.py")))["check"]
FIRST = "| 0001 | 2026-12-26 | Queue | replaced by 0002 | It was slow. | [page](decisions/0001-queue.md) |"
SECOND = "| 0002 | 2026-12-27 | Other queue | adopted | It is fast. | [numbers](speed.md#a-b-and-c) |"
PAGE = "# 0001 Queue\n\nSee [the index](../decisions.md).\n"


class Decisions(unittest.TestCase):
    def problems(self, *rows, page=PAGE, name="0001-queue.md"):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "docs/decisions").mkdir(parents=True)
            (root / "docs/decisions.md").write_text("\n".join(rows) + "\n")
            (root / "docs/speed.md").write_text("# Speed\n\n## A, `b` and c\n")
            (root / "docs/decisions/template.md").write_text("[later](NNNN.md)\n")
            if page:
                (root / "docs/decisions" / name).write_text(page)
            return "\n".join(check(root))

    def rejects(self, message, *rows, **page):
        self.assertIn(message, self.problems(*rows, **page))

    def test_good_log(self):
        self.assertEqual(self.problems(FIRST, SECOND), "")

    def test_numbers(self):
        self.rejects("expected number 0002", FIRST, FIRST, SECOND)
        self.rejects("expected number 0001", SECOND)
        self.rejects("no rows")

    def test_cells(self):
        self.rejects("not a date", FIRST, SECOND.replace("12-27", "13-27"))
        self.rejects("not a date", FIRST, SECOND.replace("2026-12-27", "20261227"))
        self.rejects("reason is empty", FIRST, SECOND.replace("It is fast.", ""))
        self.rejects("expected 6 cells", FIRST, SECOND.replace("It is fast. |", ""))

    def test_status(self):
        self.rejects("unknown status", FIRST, SECOND.replace("adopted", "done"))
        self.rejects("unknown status", FIRST.replace(" by 0002", ""), SECOND)
        self.rejects("0009 does not exist", FIRST.replace("0002", "0009"), SECOND)
        self.rejects("circle", FIRST.replace("by 0002", "by 0001"), SECOND)
        self.rejects("circle", FIRST, SECOND.replace("adopted", "replaced by 0001"))

    def test_links(self):
        self.rejects("no link", FIRST, SECOND.replace("[numbers](speed.md#a-b-and-c)", "speed"))
        self.rejects("no such file", FIRST, SECOND.replace("speed.md", "gone.md"))
        self.rejects("no such heading", FIRST, SECOND.replace("#a-b-and-c", "#gone"))
        self.rejects("no such file", FIRST, SECOND, page=PAGE.replace("../decisions.md", "gone.md"))

    def test_pages(self):
        self.rejects("no such file", FIRST, SECOND, page=None)
        self.rejects("row 0002 does not link", FIRST, SECOND, name="0002-other.md")
        shared = SECOND.replace("speed.md#a-b-and-c", "decisions/0001-queue.md")
        self.assertEqual(self.problems(FIRST, shared), "")
        self.rejects("row 0001 does not link", FIRST.replace("decisions/0001-queue.md", "speed.md"), shared)
        self.rejects("title has to start", FIRST, SECOND, page="# Queue\n")
        self.rejects("longer than", FIRST, SECOND, page=PAGE + "\n" * 50)


if __name__ == "__main__":
    unittest.main()
