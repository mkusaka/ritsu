"""Check which statements swap-calls.py takes for neighbors."""
from pathlib import Path
import runpy
import unittest

swaps = runpy.run_path(str(Path(__file__).with_name("swap-calls.py")))["swaps"]
SOURCE = """
impl Room {
    fn close(&self) {
        let waiting = self.shut();
        // They can stop.
        waiting
            .into_values()
            .for_each(|waker| call(waker));
        if self.last {
            self.driver.close();
        }
        self.end.notify_all();
    }

    fn leave(&self) -> bool {
        discard(self.old);
        return true;
    }
}
"""


class Swap(unittest.TestCase):
    def test_import_is_not_a_call(self):
        source = "use super::Io;\nuse crate::task::discard;\n"
        self.assertEqual(list(swaps(Path("polling.rs"), source)), [])

    def test_test_only_files_are_not_mutated(self):
        for path in ["driver_tests.rs", "io/removal_tests.rs", "ready/tests.rs"]:
            self.assertEqual(list(swaps(Path(path), SOURCE)), [])
        self.assertTrue(list(swaps(Path("io/test_clock.rs"), SOURCE)))

    def test_test_module_does_not_hide_later_production(self):
        source = '''\
#[cfg(test)]
mod outside;
#[cfg(all(test, not(miri)))]
mod inline {
    fn ignored() {
        discard(r#"
}
"#);
        touch();
    }
}
fn kept() {
    touch();
    discard(value);
}
'''
        found = [(line, name) for line, name, _ in swaps(Path("runtime.rs"), source)]
        self.assertEqual(found, [(14, "swap with the statement before in kept")])

    def test_not_test_module_is_production(self):
        source = '''\
#[cfg(not(test))]
mod production {
    fn kept() {
        touch();
        discard(value);
    }
}
'''
        self.assertEqual(len(list(swaps(Path("runtime.rs"), source))), 1)

    def test_neighbors(self):
        found = [(line, name.split()[-3]) for line, name, _ in swaps(Path("room.rs"), SOURCE)]
        self.assertEqual(found, [(8, "before"), (8, "after"), (10, "after")])

    def test_only_the_order_changes(self):
        for _, _, changed in swaps(Path("room.rs"), SOURCE):
            self.assertNotEqual(changed, SOURCE)
            self.assertEqual(sorted(changed.splitlines()), sorted(SOURCE.splitlines()))
        last = [changed for *_, changed in swaps(Path("room.rs"), SOURCE)][-1]
        self.assertLess(last.index("notify_all"), last.index("driver.close"))


if __name__ == "__main__":
    unittest.main()
