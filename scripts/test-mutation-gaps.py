"""Checks of mutation-gaps.py."""
from importlib import util
from pathlib import Path
from unittest import mock
import contextlib
import io
import json
import os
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

    def test_a_marked_operator_distinguishes_two_on_the_same_line(self):
        text = "same  a.rs  replace | with ^ in f  a | b [|] c  b and c are disjoint\n"
        (self.root / "a.rs").write_text("\n    a  | b  |  c\n")
        first = "a.rs:2:8: replace | with ^ in f"
        self.results([first, "a.rs:2:13: replace | with ^ in f"])
        self.assertEqual(self.judge(text)[1], [(first, ("a.rs", "replace | with ^ in f", "a [|] b | c"))])

    def test_an_open_baseline_entry_does_not_allow_a_new_deleted_operator(self):
        mutation = "delete ! in f"
        text = f"open 2027-01-03  a.rs  {mutation}  [!]a & !b  observed in the baseline\n"
        (self.root / "a.rs").write_text("\n   !a & !b\n")
        first, other = (f"a.rs:2:{column}: {mutation}" for column in (4, 9))
        self.results([first])
        self.assertEqual(self.judge(text)[1], [])
        self.results([first, other])
        self.assertEqual(self.judge(text)[1], [(other, ("a.rs", mutation, "!a & [!]b"))])

    def test_a_swap_with_context_does_not_allow_another_identical_line(self):
        mutation = "swap with the statement after in f"
        text = f"same  a.rs  {mutation}  drop(gate); [let n = count;]  local copy\n"
        (self.root / "a.rs").write_text("\n  drop(gate);\n  // the copy\n  let n = count;\n  drop(gate);\n  deliver();\n")
        other = f"a.rs:5:1: {mutation}"
        self.results([f"a.rs:2:1: {mutation}", other])
        self.assertEqual(self.judge(text)[1], [(other, ("a.rs", mutation, "drop(gate); [deliver();]"))])

    def test_an_ordinary_baseline_key_can_distinguish_repeated_lines(self):
        mutation = "replace - with / in f"
        text = f"open 2027-01-03  a.rs  {mutation}  n [-] 1 [send(); }} alarm();]  observed in the baseline\n"
        (self.root / "a.rs").write_text("n - 1\nsend();\n}\nalarm();\nn - 1\nsend();\n}\npark();\n")
        first, other = (f"a.rs:{line}:3: {mutation}" for line in (1, 5))
        self.results([first, other])
        self.assertEqual(self.judge(text)[1], [(other, ("a.rs", mutation, "n [-] 1"))])

    def test_a_body_starting_on_a_blank_line_uses_its_first_source_line(self):
        (self.root / "a.rs").write_text("fn f() {\n\n    x > 0\n}\n")
        self.results(["a.rs:2:1: replace f -> bool with true"])
        text = "open 2027-01-03  a.rs  replace f -> bool with true  x > 0  observed in the baseline\n"
        self.assertEqual(self.judge(text)[1], [])

    def test_a_new_survivor_or_a_changed_line_fails(self):
        self.assertEqual(len(self.judge("# nothing\n")[1]), 1)
        changed = "same  a.rs  replace > with < in f  y > 0  x is never 0\n"
        self.assertEqual(len(self.judge(changed)[1]), 1)

    def hang(self, log):
        name = "a.rs:2:7: replace > with == in f"
        self.results([], timeout=[name])
        (self.out / "a.log").write_text(log)
        result = {"summary": "Timeout", "scenario": {"Mutant": {"name": name}}, "log_path": "a.log"}
        (self.out / "outcomes.json").write_text(json.dumps({"outcomes": [result]}))

    def test_a_run_that_was_only_slow_is_a_survivor(self):
        late = "test a has been running for over 60 seconds\n"
        for log in ("", "test a ... ok\n", late + "test a ... ok\n", late + "     Running b\ntest c ... ok\n"):
            self.hang(log)
            report, new = self.judge("")
            self.assertEqual(len(new), 1, log)
            self.assertIn("1 of 2 mutations noticed, 50%, 0 of them by a hang", report[0])

    def test_a_hang_counts_as_noticed(self):
        self.hang("     Running b\ntest c ... ok\ntest a has been running for over 60 seconds\n")
        self.assertIn("2 of 2 mutations noticed, 100%, 1 of them by a hang", self.judge("")[0][0])

    def test_a_run_that_ended_early_has_no_verdict(self):
        self.results([])
        self.assertIsNone(gaps.unfinished(self.out))
        (self.out / "unviable.txt").write_text("")
        (self.out / "mutants.json").write_text("[{}]")
        self.assertIsNone(gaps.unfinished(self.out))
        (self.out / "mutants.json").write_text("[{}, {}]")
        self.assertIn("only 1 of 2 mutations", gaps.unfinished(self.out))
        # Without the page of a real job.
        with mock.patch.dict(os.environ, GITHUB_STEP_SUMMARY=""), contextlib.redirect_stdout(io.StringIO()):
            for output in (self.out, self.root / "nothing"):
                with self.assertRaisesRegex(SystemExit, "No verdict"):
                    gaps.main([output])

    def test_the_form_of_the_list(self):
        for line in ("open  a.rs  m  x  r", "same  a.rs  m  x", "sure  a.rs  m  x  r"):
            self.assertEqual(len(gaps.listed(line)[1]), 1, line)
        self.assertEqual(gaps.listed("open 2026-12-28  a.rs  m  x  r")[1], [])
        self.assertEqual(len(gaps.listed("same  a.rs  m  x  r\n" * 2)[1]), 1)


unittest.main()
