#!/usr/bin/env python3
"""Release-code controls: five planted costs plus a separately built duplicate."""
import json
import runpy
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
RANGES = '''
#[inline(never)]
pub fn light(x: usize) { black_box(x); }
#[inline(always)]
fn heavy(x: usize) { black_box(Box::new(x)); }
pub fn twins(x: usize) { light(x); heavy(x); } // twins
#[inline(never)]
pub fn chain(x: usize) -> usize {
    black_box(x) // chain start
        .wrapping_add(black_box(x))
        .wrapping_mul(black_box(x)) // chain end
}
macro_rules! boxed { ($x:expr) => { black_box(Box::new($x)); } } // macro def
pub fn from_macro(x: usize) { boxed!(x); } // macro call
#[inline(never)]
pub fn locked(m: &std::sync::Mutex<usize>) { *m.lock().unwrap() += 1; }
#[inline(never)]
pub fn removed(x: usize) {
    let _discarded = x.wrapping_add(3); // removed
    black_box(x);
}
#[inline(never)]
pub fn identity<T: Copy>(value: T) -> T { black_box(value) } // generic
pub fn narrow(v: u8) -> u8 { identity(v) }
pub fn wide(v: u64) -> u64 { identity(v) }
'''
PLANTS = '''    black_box(Arc::clone(arc)); // arc
    black_box(Box::new(n)); // box
    atom.fetch_add(n, std::sync::atomic::Ordering::Relaxed); // atomic
    if n == 42 { panic!("planted panic"); } // panic
    dst.copy_from_slice(src); // copy
'''


class IrDebug(unittest.TestCase):
    def test_column_boundaries(self):
        span_type = runpy.run_path(str(SCRIPT))['Span']
        span = span_type.parse('src/lib.rs:7:4-9:8')
        self.assertEqual([span.match(('src/lib.rs', row, '', col, '')) for row, col in
                          ((7, 3), (7, 4), (8, 0), (9, 0), (9, 8), (9, 9))], [0, 2, 2, 1, 2, 0])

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
                self.assertIn('no changes', run(*cmd, '--view', view))
            source.write_text(BASE.replace('    black_box((arc, atom, n, src, dst));', PLANTS.rstrip()))
            output = run(*cmd)
            lines = {line.split('// ', 1)[1]: i for i, line in enumerate(source.read_text().splitlines(), 1) if '// ' in line}
            expected = {'arc': r'atomic: .*Arc::clone', 'box': r'alloc: .*Box',
                        'atomic': r'atomic: atomicrmw add monotonic', 'panic': r'panic edge:', 'copy': r'copy: memcpy 512 B'}
            for name, pattern in expected.items():
                self.assertRegex(output, rf'(?m)^\+ {pattern}.*src/lib\.rs:{lines[name]}\b')
            self.assertNotIn('+ indirect/dyn?', output)
            self.assertRegex(run('python3', 'scripts/ir-debug.py', 'probe::probe', '--view', 'facts'), r'indirect/dyn\?: indirect call')
            self.assertIn('fn probe(', run('python3', 'scripts/ir-debug.py', 'probe::probe', '--view', 'mir'))
            with source.open('a') as file:
                file.write(RANGES)
            cli = ('python3', 'scripts/ir-debug.py', '-p', 'probe')
            rows = {line.rsplit('// ', 1)[1]: (i, line) for i, line in enumerate(source.read_text().splitlines(), 1) if '// ' in line}

            def query(*args, status=0, stdin=None):
                proc = subprocess.run((*cli, '--json', *args), cwd=root, input=stdin, text=True, capture_output=True)
                self.assertEqual(proc.returncode, status, proc.stderr + proc.stdout[:500])
                receipt = json.loads(proc.stdout)
                self.assertEqual(receipt['version'], 1)
                return receipt

            missing = query('probe::prob', status=3)
            self.assertIn('did you mean probe::probe', missing['results'][0]['facts'][1]['text'])
            inlined = query('probe::heavy', status=3)['results'][0]['facts']
            self.assertTrue(any(f['kind'] == 'inline body' and f['data']['name'] == 'probe::twins' for f in inlined))
            ambiguous = query('probe::identity', status=4)
            names = {f['data']['name']: f['data']['selector'] for f in ambiguous['results'][0]['facts'] if f['kind'] == 'suggestion'}
            for name, selector in names.items():
                facts = query(selector, '--view', 'facts')['results'][0]['facts']
                self.assertTrue(any(r['kind'] == 'instance' and r['data']['asm_instructions'] for r in facts), name)
            self.assertEqual(set(names), {'probe::identity::<u8>', 'probe::identity::<u64>'})

            def loc(label, token=None):
                i, line = rows[label]
                if token:
                    start = line.index(token) + 1
                    return f'src/lib.rs:{i}:{start}-{i}:{start + len(token) - 1}'
                return f'src/lib.rs:{i}'

            def selected(*args):
                facts = query(*args, '--view', 'ir')['results'][0]['facts']
                return [f['data'] for f in facts if f['kind'] == 'instruction']

            light = selected(loc('twins', 'light(x)'))
            self.assertTrue(light)
            self.assertFalse(any(f['cost'] == 'alloc' for f in light))
            heavy = selected(loc('twins', 'heavy(x)'))
            self.assertTrue(any(f['cost'] == 'alloc' and f['owner'] == 'probe::twins' for f in heavy))
            self.assertTrue(any(f['cost'] == 'alloc' for f in selected(loc('macro def'))))
            self.assertTrue(any(f['cost'] == 'alloc' for f in selected(loc('macro call'))))
            self.assertRegex(run(*cli, 'probe::locked', '--view', 'facts'), r'lock: .*Mutex')
            generic = selected(loc('generic'))
            self.assertEqual({f['owner'] for f in generic}, set(names))
            chain = selected(f"{loc('chain start')}-{rows['chain end'][0]}")
            self.assertGreater(len({p['line'] for f in chain for p in f['locations'] if p['file'] == 'src/lib.rs'}), 1)
            optimized = query(loc('removed'))['results'][0]
            self.assertEqual(optimized['status'], 'found')
            self.assertEqual(optimized['facts'][0]['data']['status'], 'no_attributed_code')
            self.assertEqual(query('src/missing.rs:1', status=3)['results'][0]['status'], 'not_found')
            mixed = query('--input-json', '-', stdin=json.dumps([loc('twins', 'heavy(x)'), 'probe::light']))
            self.assertEqual([r['status'] for r in mixed['results']], ['found', 'found'])
            self.assertGreater(mixed['omitted'], 0)
            self.assertLessEqual(len(run(*cli, *([loc('twins')] * 8)).splitlines()), 40)
            changed = query('--changed', 'HEAD')
            self.assertTrue(all(r['query'].startswith('src/lib.rs:') for r in changed['results']))
            (root / 'perf/baseline').mkdir(parents=True)
            (root / 'perf/baseline/costgate-functions.json').write_text(json.dumps({'aarch64/test/probe/core/instructions': {'probe::light': 65}}))
            profile = root / 'profile.json'
            capture = dict(version=1, lost=0, workload=['fixture'], settings=[None] * 5 + ['ns'], sha256='fixture',
                           rows=[['main', 'user', ['probe::light'], False, 500, 20],
                                 ['main', 'user', ['probe::twins'], False, 500, 80]])
            profile.write_text(json.dumps(capture))
            measured = query('probe::light', '--profile-capture', str(profile), '--view', 'facts')['results'][0]['facts']
            by_kind = {row['kind']: row['data'] for row in measured}
            self.assertEqual((by_kind['count']['value'], by_kind['count']['operations']), (65, 16))
            self.assertEqual((by_kind['profile']['weight'], by_kind['profile']['total']), (20, 100))
            self.assertEqual(by_kind['callers']['name'], 'probe::twins')
            (root / 'src/lib.rs').write_text('invalid Rust!\n')
            self.assertEqual(query('probe::probe', status=5)['results'][0]['status'], 'build_failed')


if __name__ == '__main__':
    unittest.main()
