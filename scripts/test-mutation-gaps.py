"""Checks of mutation-gaps.py."""
from importlib import util
from pathlib import Path
import tempfile
import unittest

spec = util.spec_from_file_location("gaps", Path(__file__).with_name("mutation-gaps.py"))
gaps = util.module_from_spec(spec)
spec.loader.exec_module(gaps)


class Gaps(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (self.root / "a.rs").write_text("fn f() {\n    x  > 0\n}\n")
        self.out = self.root / "out"
        self.out.mkdir()
        self.results(["a.rs:2:7: replace > with < in f"])

    def results(self, missed, caught=("a.rs:1:1: replace f with ()",), timeout=()):
        for kind, lines in (("missed", missed), ("caught", caught), ("timeout", timeout)):
            (self.out / f"{kind}.txt").write_text("".join(f"{line}\n" for line in lines))

    def judge(self, text):
        known, wrong = gaps.listed(text)
        self.assertEqual(wrong, [])
        return gaps.judge([self.out], known, self.root)

    def test_a_known_survivor_passes_wherever_its_line_is(self):
        text = "same  a.rs  replace > with < in f  x > 0  x is never 0\n"
        self.assertEqual(self.judge(text)[1], [])
        (self.root / "a.rs").write_text("\n\nfn f() {\n    x > 0\n}\n")
        self.results(["a.rs:4:7: replace > with < in f"])
        self.assertEqual(self.judge(text)[1], [])

    def test_a_new_survivor_or_a_changed_line_fails(self):
        self.assertEqual(len(self.judge("# nothing\n")[1]), 1)
        changed = "same  a.rs  replace > with < in f  y > 0  x is never 0\n"
        self.assertEqual(len(self.judge(changed)[1]), 1)

    def test_a_hang_counts_as_noticed(self):
        self.results([], timeout=["a.rs:2:7: replace > with == in f"])
        self.assertIn("2 of 2 mutations noticed, 100%, 1 of them by a hang", self.judge("")[0][0])

    def test_the_form_of_the_list(self):
        for line in ("open  a.rs  m  x  r", "same  a.rs  m  x", "sure  a.rs  m  x  r"):
            self.assertEqual(len(gaps.listed(line)[1]), 1, line)
        self.assertEqual(gaps.listed("open 2026-12-28  a.rs  m  x  r")[1], [])
        self.assertEqual(len(gaps.listed("same  a.rs  m  x  r\n" * 2)[1]), 1)


unittest.main()
