#!/usr/bin/env python3
"""Project the exit snapshot and join decision at a locked deadline cut."""
import os
import re
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CRATE = ROOT / 'crates/ritsu'
SOURCE = (CRATE / 'src/runtime/shutdown.rs').read_text()
TEMPLATE = (CRATE / 'proofs/shutdown.rs').read_text()


def change(text, old, new):
    if text.count(old) != 1:
        raise ValueError(f"expected exactly one {old}")
    return text.replace(old, new)


def capture(pattern):
    matches = re.findall(pattern, SOURCE)
    if len(matches) != 1:
        raise ValueError(f"expected exactly one {pattern}")
    return matches[0]


def project():
    predicate = capture(r'let left = \(0\.\.running\.len\(\)\)\.filter\(\|&id\| (.+)\);')
    join = capture(r'for \(id, worker\) in self\.threads\.drain\(\.\.\)\.enumerate\(\) \{\s*'
                   r'if (.+) \{\s*let _ = worker\.join\(\);\s*\}\s*\}')
    other = capture(r'running\.iter\(\)\.all\(\|r\| (.+)\) \{')
    join = change(join, f'running.iter().all(|r| {other})', 'absent(running,id)')
    other = change(other, 'r.index', 'index')
    # Keep the actual caller argument, position-to-index mapping and output
    # field. The diagnostics label is not used to decide whether to join.
    capture(r'let caller = self\.current_worker\(\);\s*'
            r'let running = self\.exits\.wait\(caller, deadline\);\s*for \(id, worker\)')
    capture(r'if left\.clone\(\)\.next\(\)\.is_none\(\) \{\s*return Vec::new\(\);\s*\}')
    capture(r'Some\(Duration::ZERO\) => \{\s*return left\s*'
            r'\.map\(\|index\| RunningWorker \{\s*index,\s*'
            r'#\[cfg\(feature = "diagnostics"\)\]\s*task: [^\n]+,\s*\}\)\s*\.collect\(\);')
    code = change(TEMPLATE, '// FILTER', predicate)
    code = change(code, '// OTHER', other)
    return change(code, '// JOIN', join)


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(dir=ROOT / '.tools') as temp:
        path = Path(temp) / 'shutdown.rs'
        code = project()
        path.write_text(code)
        verus = os.getenv('VERUS', '.tools/verus-x86-linux/verus')
        subprocess.run([verus, path], check=True)
        for before, after, target, failure in [
            ('running[id] && Some(id) != caller', 'running[id]', 'collect', 'precondition not satisfied'),
            ('Some(id) != caller && absent(running,id)', 'absent(running,id)',
             'join_worker', 'postcondition not satisfied'),
        ]:
            path.write_text(change(code, before, after))
            run = subprocess.run([verus, path, '--verify-root', '--verify-function', target],
                                 stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            if not run.returncode or failure not in run.stdout:
                raise RuntimeError(f'unexpected shutdown mutation result for {target}\n{run.stdout}')
            print(f'Rejected shutdown mutation in {target}')
