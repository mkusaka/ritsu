"""Check which slow checks scripts/landing.py runs for a change."""
import contextlib
import io
import os
from pathlib import Path
import runpy
import shlex
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
LANDING = runpy.run_path(str(ROOT / "scripts/landing.py"))
RULES = runpy.run_path(str(ROOT / "scripts/ci-select.py"))


class Changed(LANDING["Branch"]):
    """HEAD with some files changed, compared with HEAD."""
    def __init__(self, *paths):
        self.rules, self.compiler = RULES, "1"
        files = RULES["tree"]()
        missing = set(paths) - files.keys()
        assert not missing, f"The tests name files that are gone: {missing}"
        read = lambda path: (ROOT / path).read_text(errors="replace")
        self.old = RULES["Tree"](files, read)
        self.new = RULES["Tree"]({p: blob + ("0" if p in paths else "") for p, blob in files.items()}, read)
        self.moved = set(paths)


def names(*paths):
    return [name for name, *_ in Changed(*paths).checks()]


class Landing(unittest.TestCase):
    def test_a_page_needs_nothing(self):
        self.assertEqual(names("docs/progress.md"), [])
        self.assertEqual(Changed("docs/progress.md").left(), [])

    def test_a_package_brings_those_that_build_on_it(self):
        core = Changed("crates/ritsu/src/lib.rs").affected()
        self.assertLessEqual({"ritsu", "ritsu-http", "ritsu-core-proto"}, core)
        self.assertLessEqual({"ritsu", "ritsu-core-proto"}, Changed("crates/ritsu/src/core/runtime.rs").affected())
        proto = Changed("crates/ritsu-core-proto/tests/threads.rs").affected()
        self.assertIn("ritsu-core-proto", proto)
        self.assertNotIn("ritsu", proto)

    def test_an_included_file_counts(self):
        # The prototype takes this file with #[path], and its example once failed only there.
        self.assertIn("ritsu-core-proto", Changed("crates/ritsu/src/process.rs").affected())

    def test_examples_in_comments_run(self):
        self.assertTrue(any("--doc" in shlex.split(name) for name in names("crates/ritsu/src/process.rs")))

    def test_loom_and_the_controls_follow_their_files(self):
        self.assertIn("models", names("crates/verus-async/src/waiter.rs"))
        heavy = [name for name, *_ in Changed("crates/verus-async/src/machine.rs").heavy("1", "1")]
        self.assertIn("liveness", heavy)
        self.assertEqual(Changed("docs/progress.md").heavy("1", "1"), [])

    def test_controls_cannot_defer_a_move_or_a_direct_edit(self):
        suite = 'runtime-controls'
        for path in ('scripts/slot-control.sh', 'crates/verus-memory/src/transitions.rs'):
            self.assertTrue(Changed(path).required(suite))
        branch = Changed('crates/verus-memory/proofs/support/box_steps.rs')
        self.assertFalse(branch.required(suite))
        old = 'crates/verus-memory/src/box_steps.rs'
        branch.old = RULES['Tree']({**branch.old.files, old: 'old'}, branch.old.read)
        branch.moved.add(old)
        self.assertTrue(branch.required(suite))

    def test_the_changed_package_comes_first(self):
        found = [n for n in names("crates/ritsu/src/lib.rs") if "--no-tests=pass" in n]
        self.assertEqual(found[0].split()[-2:], ["-p", "ritsu"] if "ritsu-core-proto" not in found[0] else ["-p", "ritsu-core-proto"])
        self.assertEqual(len(found), 2)
        self.assertIn("ritsu-http", found[1])
        self.assertNotIn("ritsu-http", found[0])

    def test_a_hung_test_fails_without_a_pass(self):
        run = LANDING["run"]
        with tempfile.TemporaryDirectory() as folder:
            store = Path(folder)
            run.__globals__["has_room"] = lambda: True
            self.addCleanup(run.__globals__.__setitem__, "has_room", LANDING["has_room"])
            run.__globals__["STORE"] = store
            self.addCleanup(run.__globals__.__setitem__, "STORE", LANDING["STORE"])
            with contextlib.redirect_stdout(io.StringIO()) as report:
                result = run("hung test", ["bash", "-c", "echo planted; sleep 60"], "key", os.environ, 1)
            self.assertIs(result, False)
            self.assertIn("planted", report.getvalue())
            self.assertFalse((store / "key").exists())

    def test_a_suite_ends_with_its_time(self):
        with tempfile.TemporaryDirectory() as folder:
            mark = Path(folder) / "scratch"
            script = f"trap 'rm {mark}' EXIT; touch {mark}; sleep 60 & wait"
            with open(os.devnull, "wb") as output:
                execute = LANDING["execute"]
                self.assertIsNone(execute(["bash", "-c", script], os.environ, output, 1))
                self.assertFalse(mark.exists(), "it cleans up")
                self.assertEqual(execute(["bash", "-c", "exit 3"], os.environ, output, 60), 3)
                self.assertEqual(execute(["true"], os.environ, output, None), 0)

    def test_one_branch_at_a_time(self):
        with tempfile.TemporaryDirectory() as folder:
            alone = LANDING["alone"]
            alone.__globals__["STORE"] = Path(folder)
            self.addCleanup(alone.__globals__.__setitem__, "STORE", LANDING["STORE"])
            times = iter(range(100))
            first = alone(0, lambda: 0)
            self.assertIsNotNone(first)
            self.assertIsNone(alone(3, lambda: next(times), lambda _: None))
            first.close()
            self.assertIsNotNone(alone(0, lambda: 0))

    def test_every_test_of_the_suite_is_known(self):
        found = LANDING["commands"](Changed().new.commands("stable"))
        self.assertGreater(len(found), 5)
        everything = names("Cargo.lock")
        for command in found:
            kept = [w for w in shlex.split(command) if w.startswith("--test") or w == "--doc" or w == "--example"]
            self.assertTrue(any(all(w in shlex.split(n) for w in kept) for n in everything), command)

    def test_an_older_commit_can_be_read(self):
        # The other tests take both sides from one commit. CI fetches only the newest one.
        first = RULES["git"]("rev-list", "-n", "2", "HEAD").split()[-1]
        branch = LANDING["Branch"](first, RULES)
        self.assertIsInstance(branch.left(), list)
        self.assertIsInstance(branch.checks(), list)
        self.assertIsInstance(branch.heavy("1", "1"), list)

    def test_a_loop_gives_a_command_for_each_value(self):
        commands = LANDING["commands"]
        text = 'for a in one two; do\n  cargo +stable run -p x -- "a=$a" b\ndone\ncargo +stable test -p y'
        self.assertEqual(commands(text), ['cargo +stable run -p x -- "a=one" b', 'cargo +stable run -p x -- "a=two" b', "cargo +stable test -p y"])
        with self.assertRaises(SystemExit):
            commands('cargo +stable test -p "$other"')

    def test_a_command_is_narrowed(self):
        narrow = LANDING["narrow"]
        words, chosen = narrow("cargo +stable test --workspace --exclude c --features a/x --doc", {"a", "b", "c"}, {"a", "c"})
        self.assertEqual((shlex.join(words), chosen), ("cargo +stable test --features a/x --doc -p a", ["a"]))
        words, _ = narrow("cargo +stable test --workspace --features a/x --doc", {"b"}, {"b"})
        self.assertEqual(shlex.join(words), "cargo +stable test --doc -p b")
        self.assertIsNone(narrow("cargo +stable nextest run -p a --test t", {"b"}, set()))

    def test_a_full_disk_is_waited_for(self):
        def room(*spaces):
            left, pauses = iter(spaces), []
            with contextlib.redirect_stdout(io.StringIO()) as output:
                found = LANDING["has_room"](lambda: next(left, spaces[-1]), pauses.append)
            return found, len(pauses), output.getvalue().count("Waiting for space")
        self.assertEqual(room(25), (True, 0, 0))
        self.assertEqual(room(24, 20, 26), (True, 2, 2))
        self.assertEqual(room(24), (False, LANDING["MINUTES"], LANDING["MINUTES"]))

    def test_the_key_follows_only_what_a_check_reads(self):
        def keys(*paths):
            return {name: key for name, _, key in Changed(*paths).checks()}
        one = keys("crates/ritsu/src/core/runtime.rs")
        self.assertEqual(one, keys("crates/ritsu/src/core/runtime.rs", "docs/progress.md"))
        # Both are owned by ritsu; duty.rs is also imported directly by a shell test.
        both = keys("crates/ritsu/src/core/runtime.rs", "crates/ritsu/src/core/task.rs")
        self.assertTrue(one.keys() <= both.keys() and all(one[n] != both[n] for n in one))


if __name__ == "__main__":
    unittest.main()
