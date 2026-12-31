from pathlib import Path
import runpy
import unittest

script = runpy.run_path(str(Path(__file__).with_name('test-cuts.py')))
cuts, explained = script['cuts'], script['explained']
OLD = '#[test]\nfn a() {\n    assert_eq!(reads(), 1 + n, "again");\n}\n'


class CutTests(unittest.TestCase):
    def test_cuts(self):
        path = 'crates/x/tests/a.rs'
        self.assertEqual(cuts([(path, OLD, OLD + '#[test]\nfn b() { assert!(x); }')], ()), [])
        # Moved to another file and wrapped by the formatter.
        moved = OLD.replace('(reads(), 1 + n, "again")', '(\n reads(),\n 1 + n,\n "again",\n)')
        self.assertEqual(cuts([(path, OLD, ''), ('crates/x/tests/b.rs', '', moved)], ()), [])
        self.assertEqual(cuts([(path, OLD, OLD.replace('fn a', 'fn b'))], ()), ['test a'])
        # A changed expected value is not seen. A dropped assertion is, also beside new ones elsewhere.
        self.assertEqual(cuts([(path, OLD, OLD.replace('1 + n', '(1 + n).min(2)'))], ()), [])
        dropped = OLD.replace('    assert_eq!(reads(), 1 + n, "again");\n', '')
        other = ('crates/x/tests/b.rs', '', '#[test]\nfn b() { assert!(x); }')
        self.assertEqual(cuts([(path, OLD, dropped), other], ()), [f'1 fewer assertions in {path}'])
        # A model can hide a defect by an added line as well.
        self.assertEqual(cuts([(path, OLD, OLD + 'fn c() {}')], (path,)), [f'fuzz model {path}'])
        self.assertEqual(cuts([(path, OLD, OLD + '// c')], (path,)), [])

    def test_explained(self):
        self.assertTrue(explained('4c4b9cca00', 'Subject\n\nTests: why', ''))
        self.assertTrue(explained('4c4b9cca00', 'Subject', 'Subject\n\nTests 4c4b9cca: why\n'))
        for own, later in (('Tests:', ''), ('Subject', 'Tests: why'), ('Subject', 'Tests 51bfdaa7: why')):
            self.assertFalse(explained('4c4b9cca00', own, later))


if __name__ == '__main__':
    unittest.main()
