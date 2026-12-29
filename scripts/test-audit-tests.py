from pathlib import Path
import runpy
from tempfile import TemporaryDirectory
import unittest

check = runpy.run_path(str(Path(__file__).with_name('audit-tests.py')))['check']


class AuditTests(unittest.TestCase):
    def test_citations_and_counterparts(self):
        with TemporaryDirectory() as tmp:
            crates = Path(tmp).resolve()
            old = crates / 'ritsu/tests'
            new = crates / 'ritsu-core-proto/tests'
            old.mkdir(parents=True)
            new.mkdir(parents=True)
            (old / 'a.rs').write_text('#[test]\nfn first() {}\n#[test]\nfn second() {}\nfn helper() {}')
            (old / 'b.rs').write_text('#[test]\nfn shared() {}')
            (new / 'shim.rs').write_text('#[test]\nfn second() {}\ninclude!("../../ritsu/tests/b.rs");')
            audit = '`first`, `second` (ritsu/tests/a.rs), `shared` (ritsu/tests/b.rs)'
            self.assertEqual(check(crates, audit), (3, 'ritsu/tests/a.rs first\n'))
            row = '| `ritsu/tests/a.rs` | `first` | `-p ritsu --test a` | Same module. |'
            self.assertEqual(check(crates, audit, row), (3, ''))
            for bad in (row.replace('first', 'helper'), row.replace('--test a', '--lib'),
                        row.replace('Same module.', ''), row + '\n' + row):
                with self.assertRaises(ValueError):
                    check(crates, audit, bad)
            (new / 'shim.rs').write_text('#[path = "../../ritsu/tests/b.rs"]\nmod cases;')
            self.assertEqual(check(crates, audit, row), (3, 'ritsu/tests/a.rs second\n'))
            for wrong in ('missing', 'helper', 'shared'):
                with self.assertRaisesRegex(ValueError, wrong):
                    check(crates, audit.replace('first', wrong))


if __name__ == '__main__':
    unittest.main()
