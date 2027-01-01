"""Build the proof's erased cell in a disposable archive, never the live checkout."""
from pathlib import Path

root = Path('crates/ritsu-core-proto')
if Path('.git').exists() or not (root / 'proofs/task_rights.rs').is_file():
    raise SystemExit('run only in a git archive at its root')
proof = (root / 'proofs/task_rights.rs').read_text()
cell = proof.split('pub mod cell {\nuse super::*;\n')[1].split('\n}\n\npub mod word {')[0]
# Identity is a proof stub. Keep the native check, including under optimization.
stub = 'pub fn address<T>(of: &T) -> usize { 0 }'
assert cell.count(stub) == 1
cell = cell.replace(stub, 'pub fn address<T>(of: &T) -> usize { std::ptr::from_ref(of).addr() }')
view, = (line for line in proof.splitlines() if line.startswith('pub ghost struct View '))
cell = cell.replace('verus! {', 'verus! {\n' + view, 1)
manifest = root / 'Cargo.toml'
text = manifest.read_text()
assert text.count('[dependencies]\n') == 1
manifest.write_text(text.replace('[dependencies]\n', '[dependencies]\nvstd = "=0.0.0-2026-12-27-0304"\n'))
task = root / 'src/task.rs'
old = '#[path = "task/cell.rs"]'
assert task.read_text().count(old) == 1
task.write_text(task.read_text().replace(old, '''#[cfg_attr(ritsu_model, path = "task/cell.rs")]
#[cfg_attr(not(ritsu_model), path = "task/pcell.rs")]'''))
(root / 'src/task/pcell.rs').write_text('''// Cost experiment only. PCell suppresses implicit drop.
use vstd::prelude::*;
use vstd::cell::pcell::{PCell, PointsTo};
use vstd::resource::ghost_var::*;
''' + cell + '\n')
