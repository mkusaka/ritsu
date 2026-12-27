"""The owner checker must isolate mutations and propagate every failure."""
from pathlib import Path
import runpy
from threading import Barrier
import unittest


verify = runpy.run_path(str(Path(__file__).resolve().parents[1] / "check-owner.py"))["verify_families"]


class OwnerWorkers(unittest.TestCase):
    def test_separate_mutations(self):
        barrier = Barrier(2, timeout=10)
        paths = {}

        def check(directory, verifier, source, label):
            path = Path(directory) / "same-name.rs"
            paths[label] = path
            path.write_text(source + label)
            barrier.wait()
            self.assertEqual(path.read_text(), "source-" + label)

        verify("unused", "source-", 2, [(check, "left"), (check, "right")])
        self.assertNotEqual(paths["left"], paths["right"])
        for path in paths.values():
            self.assertFalse(path.parent.exists())

    def test_failure_cleans_up(self):
        for jobs in (1, 2):
            with self.subTest(jobs=jobs):
                files = []

                def reject(directory, verifier, source):
                    path = Path(directory) / "failure.rs"
                    files.append(path)
                    path.write_text(source)
                    raise RuntimeError("surviving mutation")

                with self.assertRaisesRegex(RuntimeError, "surviving mutation"):
                    verify("unused", "source", jobs, [(reject,), (reject,)])
                self.assertTrue(files)
                self.assertTrue(all(not path.parent.exists() for path in files))


if __name__ == "__main__":
    unittest.main()
