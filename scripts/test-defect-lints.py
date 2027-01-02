"""Regression corpus for the source lints. Never execute the planted faults."""
from pathlib import Path
import re
import runpy
from tempfile import TemporaryDirectory
import unittest

ROOT = Path(__file__).resolve().parent
MODULE = runpy.run_path(str(ROOT / 'defect-lints.py'))
LINT = MODULE['diagnostics']


class DefectLints(unittest.TestCase):
    def test_report_only_marked_sites(self):
        fixture = ROOT / 'fixtures/defect-lints.rs'
        expected = [(number, match[1])
                    for number, line in enumerate(fixture.read_text().splitlines(), 1)
                    if (match := re.search(r'// (guarded-waker|interrupted-success)$', line))]
        hits = list(LINT(fixture))
        self.assertGreaterEqual(len(expected), 6)
        self.assertEqual(expected, [(line, rule) for line, rule, _ in hits])
        for _, rule, message in hits:
            self.assertIn({'guarded-waker': 'after unlocking', 'interrupted-success': 'propagate'}[rule],
                          message)

    def test_unparsed_candidate_is_not_silent(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / 'bad.rs'
            for source in ('fn item() { let lock = ; /* waker */ }',
                           'fn item() { let lock = value /* waker */ }'):
                with self.subTest(source=source):
                    path.write_text(source)
                    self.assertEqual([rule for _, rule, _ in LINT(path)], ['unparsed-source'])

    def test_http_output_preflight_must_dominate_each_route(self):
        source = b'''impl<T> Core<T> {
            async fn first(&mut self) -> R {
                if self.io.is_broken() { return Err(State); }
                match self
                    .sending.debit(1)? { Skip => Ok(()), Wire => self.io.send().await }
            }
            async fn second(&mut self) -> R {
                if self.sending.finish()? { self.io.flush().await?; }
                if self.io.is_broken() { return Err(State); }
                Ok(())
            }
            async fn third(&mut self) -> R {
                if self.io.is_broken() { return Err(State); }
                let _ = self.io.send().await;
                self.sending.finish()
            }
            async fn coupled_write(&mut self) -> R {
                self.io.send().await?;
                self.sending.finish()
            }
        }'''
        root = MODULE['PARSER'].parse(source).root_node
        self.assertFalse(root.has_error)
        self.assertEqual([checked for _, checked in MODULE['output_preflight'](root)], [True, False, False, True])


if __name__ == '__main__':
    unittest.main()
