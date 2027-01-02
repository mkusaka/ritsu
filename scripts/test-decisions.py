"""Check that the decision log check accepts a good log and names each fault."""
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("decisions.py")
MODULE = runpy.run_path(str(SCRIPT))
check = MODULE["check"]
check_trials = MODULE["check_trials"]
FIRST = "| 0001 | 2026-12-26 | Queue | replaced by 0002 | It was slow. | [page](decisions/0001-queue.md) |"
SECOND = "| 0002 | 2026-12-27 | Other queue | adopted | It is fast. | [numbers](speed.md#a-b-and-c) |"
PAGE = "# 0001 Queue\n\nSee [the index](../decisions.md).\n"


HEAD = ["# Log", "| Number | Date | Topic | Status | Reason | Evidence |", "| --- | --- | --- | --- | --- | --- |"]
TAIL = ["", *(f"Text {number}." for number in range(9)), "", "## No reason recorded"]


def row(number, topic, reason="Because.", link="decisions.md"):
    return f"| {number} | 2026-12-27 | {topic} | adopted | {reason} | [page]({link}) |"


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

    def test_trial_board_pages(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            trials = root / "docs/trials"
            trials.mkdir(parents=True)
            board = trials / "README.md"
            history = trials / "history.md"
            history.write_text("# History\n")
            row = "| `test` | Test | Inferred | No growth | Idea; 1 round | not recorded | [Trial](test.md) | — |\n"
            board.write_text(row)
            self.assertIn("no such file: test.md", "\n".join(check_trials(root)))
            trial = trials / "test.md"
            (trials / "TEMPLATE.md").write_text("# Template\n")
            trial.write_text("# Trial\n\n[Evidence](missing.md)\n")
            self.assertIn("no such file: missing.md", "\n".join(check_trials(root)))
            trial.write_text("# Trial\n")
            self.assertEqual(list(check_trials(root)), [])
            history.write_text(row)
            self.assertIn("duplicate trial ID `test`", "\n".join(check_trials(root)))
            board.write_text("# Board\n")
            self.assertEqual(list(check_trials(root)), [])
            history.write_text(row.replace("test.md", "missing.md"))
            errors = "\n".join(check_trials(root))
            self.assertIn("missing.md", errors)
            self.assertIn("no trial row for test.md", errors)


class Branches(unittest.TestCase):
    """Two branches that add decisions at the same time, with the merge rule of the repository."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        (self.root / "docs/decisions").mkdir(parents=True)
        (self.root / "scripts").mkdir()
        shutil.copy(SCRIPT, self.root / "scripts")
        shutil.copy(SCRIPT.parent.parent / ".gitattributes", self.root)
        self.git("init", "-q", "-b", "main")
        (self.root / "docs/decisions/template.md").write_text("# NNNN\n")
        rows = [row(f"{number:04}", f"Old {number}") for number in range(1, 5)]
        self.log(HEAD + rows + TAIL)
        self.commit("start")

    def git(self, *arguments):
        names = ("-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.hooksPath=/dev/null")
        command = ["git", "-C", self.root, *names, *arguments]
        return subprocess.run(command, check=True, capture_output=True, text=True).stdout

    def commit(self, subject):
        self.git("add", "-A")
        self.git("commit", "-qm", subject)

    def log(self, lines):
        (self.root / "docs/decisions.md").write_text("\n".join(lines) + "\n")

    def lines(self):
        return (self.root / "docs/decisions.md").read_text().splitlines()

    def add(self, *rows, pages=()):
        lines = self.lines()
        end = lines.index("")  # The first empty line ends the table.
        self.log(lines[:end] + list(rows) + lines[end:])
        for name, text in pages:
            (self.root / "docs/decisions" / name).write_text(text)

    def number(self):
        command = ["python3", self.root / "scripts/decisions.py", "--number", "main"]
        return subprocess.run(command, capture_output=True, text=True)

    def land(self, branch):
        """What the landing does."""
        self.git("checkout", "-q", branch)
        self.git("rebase", "-q", "main")
        result = self.number()
        if result.returncode == 0:
            self.assertEqual(bool(result.stdout), bool(self.git("status", "--porcelain", "-uno")))
            if result.stdout:
                self.git("commit", "-qa", "--amend", "--no-edit")
            self.git("checkout", "-q", "main")
            self.git("merge", "-q", "--ff-only", branch)
            self.assertEqual(self.git("status", "--porcelain"), "")
        return result

    def test_tracked_markdown_links(self):
        source = self.root / "README.md"
        target = self.root / "guide.md"
        source.write_text("[details](guide.md#details)\n")
        target.write_text('# Guide\n<a id="details"></a>\n')
        self.commit("add documentation")
        command = ["python3", self.root / "scripts/decisions.py"]
        self.assertEqual(subprocess.run(command, capture_output=True).returncode, 0)
        target.write_text("# Guide\n")
        result = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(result.returncode, 1)
        self.assertIn("README.md: no such heading: guide.md#details", result.stderr)
        target.unlink()
        result = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(result.returncode, 1)
        self.assertIn("README.md: no such file: guide.md#details", result.stderr)

    def test_two_branches_take_the_same_numbers(self):
        for branch in ("a", "b"):
            self.git("checkout", "-q", "-b", branch, "main")
            page = f"0005-{branch}.md"
            self.add(row("0005", f"First of {branch}", link=f"decisions/{page}"),
                     row("0006", f"Second of {branch}", reason=f"See 0005 of {branch}."),
                     pages=[(page, f"# 0005 {branch}\n\nAbout [this page]({page}) and 0006.\n")])
            text = f"See [it](decisions/{page}), decision 0005 and 0005 bytes.\n"
            (self.root / f"docs/{branch}.md").write_text(text)
            lines = self.lines()
            self.log([line.replace("adopted", "replaced by 0005") if f"Old {1 if branch == 'a' else 2} " in line
                      else line for line in lines] + [f"- 0006: why {branch}."])
            self.commit(branch)
        self.assertEqual(self.land("a").returncode, 0)
        result = self.land("b")
        self.assertEqual((result.returncode, result.stderr), (0, ""))
        self.assertIn("Decision 0005 is 0007", result.stdout)
        lines = self.lines()
        self.assertEqual([line.split("|")[3].strip() for line in lines if line.startswith("| 000")],
                         ["Old 1", "Old 2", "Old 3", "Old 4", "First of a", "Second of a", "First of b", "Second of b"])
        self.assertIn(row("0001", "Old 1").replace("adopted", "replaced by 0005"), lines)
        self.assertIn(row("0002", "Old 2").replace("adopted", "replaced by 0007"), lines)
        self.assertIn(row("0006", "Second of a", reason="See 0005 of a."), lines)
        self.assertIn(row("0008", "Second of b", reason="See 0007 of b."), lines)
        self.assertIn("- 0006: why a.", lines)
        self.assertIn("- 0008: why b.", lines)
        pages = sorted(path.name for path in (self.root / "docs/decisions").iterdir())
        self.assertEqual(pages, ["0005-a.md", "0007-b.md", "template.md"])
        self.assertEqual((self.root / "docs/decisions/0007-b.md").read_text(),
                         "# 0007 b\n\nAbout [this page](0007-b.md) and 0008.\n")
        self.assertEqual((self.root / "docs/b.md").read_text(),
                         "See [it](decisions/0007-b.md), decision 0007 and 0005 bytes.\n")
        self.assertEqual(self.number().stdout, "")

    def test_a_later_commit_changes_the_new_row(self):
        self.git("checkout", "-q", "-b", "b", "main")
        self.add(row("0005", "Mine"))
        self.commit("add")
        self.log([line.replace("Because.", "Because of numbers.") if "Mine" in line else line for line in self.lines()])
        self.commit("change")
        self.git("checkout", "-q", "main")
        self.add(row("0005", "Theirs"))
        self.commit("theirs")
        self.assertEqual(self.land("b").returncode, 0)
        rows = [line for line in self.lines() if "Mine" in line]
        self.assertEqual(rows, [row("0006", "Mine", reason="Because of numbers.")])

    def test_any_number_becomes_the_next_one(self):
        self.git("checkout", "-q", "-b", "b", "main")
        self.add(row("0900", "Mine", link="decisions/0900-mine.md"), pages=[("0900-mine.md", "# 0900 Mine\n")])
        self.commit("add")
        self.assertEqual(self.land("b").returncode, 0)
        self.assertTrue((self.root / "docs/decisions/0005-mine.md").exists())

    def test_a_row_that_has_landed_under_another_number(self):
        self.git("checkout", "-q", "-b", "b", "main")
        self.add(row("0005", "Mine"))
        (self.root / "docs/b.md").write_text("More.\n")
        self.commit("mine")
        self.git("checkout", "-q", "main")
        self.add(row("0005", "Theirs"), row("0006", "Mine"))
        self.commit("both")
        self.assertEqual(self.land("b").returncode, 0)
        self.assertEqual([line for line in self.lines() if "Mine" in line], [row("0006", "Mine")])

    def test_text_between_the_rows_stays(self):
        self.git("checkout", "-q", "-b", "b", "main")
        self.log(HEAD + [row(f"{number:04}", f"Old {number}") for number in range(1, 5)] + ["", "Mine.", row("0005", "Mine")])
        self.commit("mine")
        self.assertEqual(self.land("b").returncode, 0)
        self.assertEqual(self.lines()[-3:], [row("0005", "Mine"), "", "Mine."])

    def test_both_change_one_row(self):
        self.git("checkout", "-q", "-b", "b", "main")
        self.log([line.replace("Because.", "Mine.") if "Old 4 " in line else line for line in self.lines()])
        self.commit("mine")
        self.git("checkout", "-q", "main")
        self.log([line.replace("Because.", "Theirs.") if "Old 4 " in line else line for line in self.lines()])
        self.commit("theirs")
        result = self.land("b")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("0004: main and this branch changed this row", result.stderr)


if __name__ == "__main__":
    unittest.main()
