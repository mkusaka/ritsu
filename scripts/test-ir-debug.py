#!/usr/bin/env python3
"""Release-code controls: five planted costs plus a separately built duplicate."""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).with_name('ir-debug.py')
BASE = '''use std::{hint::black_box, sync::{Arc, atomic::AtomicUsize}};

#[inline(never)]
pub fn probe(arc: &Arc<usize>, atom: &AtomicUsize, n: usize,
             src: &[u8; 512], dst: &mut [u8; 512], callback: &mut dyn FnMut()) {
    black_box((arc, atom, n, src, dst));
    callback();
}
'''
PLANTS = '''    black_box(Arc::clone(arc)); // arc
    black_box(Box::new(n)); // box
    atom.fetch_add(n, std::sync::atomic::Ordering::Relaxed); // atomic
    if n == 42 { panic!("planted panic"); } // panic
    dst.copy_from_slice(src); // copy
'''


class IrDebug(unittest.TestCase):
    def test_release_diff_and_locations(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            def run(*args):
                proc = subprocess.run(args, cwd=root, text=True, capture_output=True)
                self.assertEqual(proc.returncode, 0, proc.stderr)
                return proc.stdout

            (root / 'scripts').mkdir()
            shutil.copy2(SCRIPT, root / 'scripts/ir-debug.py')
            (root / 'src').mkdir()
            source = root / 'src/lib.rs'
            source.write_text(BASE)
            (root / 'Cargo.toml').write_text('[package]\nname = "probe"\nversion = "0.0.0"\nedition = "2021"\n')
            run('cargo', '+stable', 'generate-lockfile', '--offline')
            run('git', 'init', '-q')
            run('git', 'add', 'Cargo.toml', 'Cargo.lock', 'src')
            run('git', '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-qm', 'base')
            cmd = ('python3', 'scripts/ir-debug.py', 'probe::probe', '--against', 'HEAD')
            for view in ('ir', 'asm'):
                self.assertEqual(run(*cmd, '--view', view).strip(), 'no changes')
            source.write_text(BASE.replace('    black_box((arc, atom, n, src, dst));', PLANTS.rstrip()))
            output = run(*cmd)
            lines = {line.split('// ', 1)[1]: i for i, line in enumerate(source.read_text().splitlines(), 1) if '// ' in line}
            expected = {'arc': r'atomic: .*Arc::clone', 'box': r'alloc: .*Box',
                        'atomic': r'atomic: atomicrmw add monotonic', 'panic': r'panic edge:', 'copy': r'copy: memcpy 512 B'}
            for name, pattern in expected.items():
                self.assertRegex(output, rf'(?m)^\+ {pattern}.*src/lib\.rs:{lines[name]}\b')
            self.assertNotIn('+ indirect/dyn?', output)
            self.assertRegex(run('python3', 'scripts/ir-debug.py', 'probe::probe'), r'indirect/dyn\?: indirect call')
            self.assertIn('fn probe(', run('python3', 'scripts/ir-debug.py', 'probe::probe', '--view', 'mir'))
            missing = subprocess.run(('python3', 'scripts/ir-debug.py', 'probe::not_here'), cwd=root, text=True, capture_output=True)
            self.assertNotEqual(missing.returncode, 0)
            self.assertIn('not found:', missing.stderr)
            with source.open('a') as file:
                file.write('''
#[inline(never)]
pub fn identity<T: Copy>(value: T) -> T { black_box(value) }
pub fn narrow(v: u8) -> u8 { identity(v) }
pub fn wide(v: u64) -> u64 { identity(v) }
''')
            ambiguous = subprocess.run(('python3', 'scripts/ir-debug.py', 'probe::identity'), cwd=root, text=True, capture_output=True)
            self.assertNotEqual(ambiguous.returncode, 0)
            self.assertIn('ambiguous:', ambiguous.stderr)
            self.assertIn('identity::<u8>', ambiguous.stderr)
            self.assertIn('identity::<u64>', ambiguous.stderr)


if __name__ == '__main__':
    unittest.main()
