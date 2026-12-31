"""Check include resolution and gap detection on a small synthetic workspace."""
import pathlib
import runpy
import tempfile
import unittest

from rust_source import blank

module = runpy.run_path(str(pathlib.Path(__file__).with_name("proof-coverage.py")))
Coverage, compare, table = (module[n] for n in ("Coverage", "compare", "table"))

STEPS = "macro_rules! %s { ($emit:ident) => { $emit! { fn %s(n:&mut u64) { *n += 1; } } }; }\n"
FILES = {
    "crates/ritsu/src/lib.rs": """
        mod driver;
        #[cfg(all(test, target_os = "linux"))]
        mod fixture;
        #[cfg(all(kani, feature = "extra"))]
        mod bounded_probe;
        #[cfg(feature = "extra")]
        mod extra;
        #[cfg(not(test))]
        mod plain;
        // include!("absent.rs");
        const TEXT: &str = "include!(\\"absent.rs\\"); // }";
        """,
    "crates/ritsu/src/driver.rs": """
        include!("live_steps.rs");
        macro_rules! items { ($($i:item)*) => { $($i)* }; }
        live_steps!(items);
        fn linked(s: &Mutex<Vec<u64>>, mut n: u64) { advance(&mut n); s.lock().unwrap().push(n); }
        fn bare(s: &Mutex<Vec<u64>>) { s.lock().unwrap().push(1); }
        fn reads(s: &Mutex<Vec<u64>>) -> usize { s.lock().unwrap().len() }
        fn word(a: &AtomicU64) -> char { a.store(1, Ordering::Release); '{' }
        #[cfg(test)]
        mod tests { fn helper(s: &Mutex<Vec<u64>>) { s.lock().unwrap().clear(); } }
        """,
    "crates/ritsu/src/plain.rs": 'include!("unproved_steps.rs"); unproved_steps!(items);',
    "crates/ritsu/src/fixture.rs": 'include!("dead_steps.rs"); dead_steps!(items);',
    "crates/ritsu/src/bounded_probe.rs": 'fn probe(a: &AtomicU64) { a.store(1, Ordering::Release); }',
    "crates/ritsu/src/extra.rs": 'include!("extra_steps.rs"); extra_steps!(items);',
    "crates/ritsu/src/live_steps.rs": STEPS % ("live_steps", "advance"),
    "crates/ritsu/src/unproved_steps.rs": STEPS % ("unproved_steps", "guess"),
    "crates/ritsu/src/dead_steps.rs": STEPS % ("dead_steps", "forgotten"),
    "crates/ritsu/src/extra_steps.rs": STEPS % ("extra_steps", "optional"),
    # The include alone is not a check. unproved_steps is never expanded.
    "crates/ritsu/proofs/direct.rs": """
        #[cfg(kani)]
        #[path = "../src/bounded_probe.rs"]
        mod bounded_probe;
        include!("../src/live_steps.rs"); live_steps!(checked);
        include!("../src/dead_steps.rs"); dead_steps!(checked);
        include!("../src/extra_steps.rs"); extra_steps!(checked);
        include!("../src/unproved_steps.rs");
        include!("shared/model.rs");
        """,
    "crates/ritsu/proofs/chained.rs": 'mod inner { include!("direct.rs"); }',
    "crates/ritsu/proofs/isolated.rs": "fn main() {}",
    "crates/ritsu/proofs/shared/model.rs": "spec fn step() {}",
    "crates/verus-async/temporal/bridged.rs": 'include!("part.rs"); include!("../../ritsu/proofs/shared/model.rs");',
    "crates/verus-async/temporal/part.rs": "spec fn part() {}",
    "crates/verus-async/temporal/idle.rs": "fn main() {}",
    "crates/ritsu/loom/tests/race.rs": 'include!("../../src/live_steps.rs"); live_steps!(items);',
    "scripts/temporal.sh": '"$verus" "$root/temporal/bridged.rs"\nsed s/a/b/ "$root/temporal/part.rs"\n',
}


class Workspace(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = pathlib.Path(directory.name)
        for name, text in FILES.items():
            self.write(name, text)

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def test_gaps(self):
        self.assertEqual(Coverage(self.root).gaps(), [
            "direct  crates/ritsu/src/driver.rs bare",
            "direct  crates/ritsu/src/driver.rs word",
            "model-only  crates/verus-async/temporal/bridged.rs",
            "no-production  crates/ritsu/src/dead_steps.rs dead_steps!",
            "no-proof  crates/ritsu/src/unproved_steps.rs unproved_steps!",
            "no-source  crates/ritsu/proofs/isolated.rs",
            "no-source  crates/verus-async/temporal/idle.rs",
            "not-run  crates/verus-async/temporal/idle.rs",
        ])

    def test_table(self):
        lines = table(Coverage(self.root)).splitlines()
        row = "| ritsu/live_steps `live_steps!` | ritsu/driver | ritsu/proofs/chained, ritsu/proofs/direct | ritsu/race |"
        self.assertIn(row, lines)
        self.assertTrue(any("ritsu/extra (extra)" in line for line in lines))
        # linked changes state itself, and its one shared call clears it.
        self.assertTrue(any(line.startswith("| ritsu/driver linked | ") for line in lines))
        self.assertIn("| verus-async/temporal/bridged | ritsu/proofs/chained, ritsu/proofs/direct |", lines)

    def test_unresolved_include_is_a_gap(self):
        self.write("crates/ritsu/proofs/isolated.rs", 'include!("../src/renamed.rs");')
        self.assertIn(
            "missing-source  crates/ritsu/proofs/isolated.rs -> ../src/renamed.rs", Coverage(self.root).gaps()
        )

    def test_raw_include_and_path(self):
        self.write('crates/ritsu/proofs/isolated.rs',
                   'include ! (r#"missing.rs"#); #[path = r"../src/driver.rs"] mod shared;')
        coverage = Coverage(self.root)
        self.assertIn('missing-source  crates/ritsu/proofs/isolated.rs -> missing.rs', coverage.gaps())
        self.assertNotIn('no-source  crates/ritsu/proofs/isolated.rs', coverage.gaps())

    def test_a_plain_test_clears_no_production_code(self):
        before = Coverage(self.root).gaps()
        self.write("crates/ritsu/src/helper.rs", "fn submit(n: u64) {}")
        self.write("crates/ritsu/src/other.rs", "fn bare(s: &Mutex<Vec<u64>>) { submit(1); s.lock().unwrap().push(1); }")
        self.write("crates/ritsu/src/lib.rs", FILES["crates/ritsu/src/lib.rs"] + "mod other;")
        self.write("crates/ritsu/tests/peer.rs", '#[path = "../src/helper.rs"] mod helper;')
        self.assertEqual(Coverage(self.root).gaps(), sorted([*before, "direct  crates/ritsu/src/other.rs bare"]))

    def test_common_names_do_not_clear_unrelated_atomics(self):
        self.write("crates/ritsu/src/lib.rs", FILES["crates/ritsu/src/lib.rs"] + "mod codec;")
        self.write("crates/ritsu/src/codec.rs", "fn from() {} fn push() {} fn ready() {}")
        self.write("crates/ritsu/proofs/codec.rs", '#[path = "../src/codec.rs"] mod codec;')
        self.write("crates/ritsu/src/driver.rs", FILES["crates/ritsu/src/driver.rs"] +
            "fn unrelated(a: &AtomicU64) { future::ready(Vec::push(v, u64::from(x))); a.store(1, Release); }")
        self.assertIn("direct  crates/ritsu/src/driver.rs unrelated", Coverage(self.root).gaps())

    def test_latest_definition_wins(self):
        self.write("crates/ritsu/src/other/live_steps.rs", STEPS % ("live_steps", "other"))
        self.write("crates/ritsu/proofs/isolated.rs",
            'include!("../src/live_steps.rs"); include!("../src/other/live_steps.rs"); live_steps!(checked);')
        coverage = Coverage(self.root)
        clients = {
            path.parent.name: {c.name for c in kinds["proof"]}
            for (path, macro), kinds in coverage.clients.items() if macro == "live_steps"
        }
        self.assertIn("isolated.rs", clients["other"])
        self.assertNotIn("isolated.rs", clients["src"])


class Text(unittest.TestCase):
    def test_adjacent_function_needs_its_own_contract(self):
        unverified = runpy.run_path(str(pathlib.Path(__file__).with_name("tcb.py")))["unverified"]
        checked = "#[cfg_attr(verus_only, verus_spec(ensures true))]\nfn checked() {}\n"
        text = checked + "// verus_spec is missing\npub(crate) fn helper() {}\n" + checked
        self.assertEqual(list(unverified(text)), ["helper"])

    def test_blank_keeps_offsets(self):
        text = "a /* { /* } */ \n */ '{' 'static \"}\\\"\" r#\"{\"# b // }\nc"
        clean = blank(text)
        self.assertEqual((len(clean), clean.count("\n")), (len(text), 2))
        self.assertEqual(clean.split(), ["a", "'static", "b", "c"])

    def test_compare(self):
        self.assertEqual(compare(["a", "b"], ["a", "a"]), ["new gap: a", "closed gap: b"])
        self.assertEqual(compare(["a"], ["a"]), [])


if __name__ == "__main__":
    unittest.main()
