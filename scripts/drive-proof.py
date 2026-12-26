#!/usr/bin/env python3
"""Read the live atomic admission branches into the worker service proof."""
import os
import re
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SUPPORT = ROOT / 'crates/ritsu/proofs/support'
SOURCE = (ROOT / 'crates/ritsu/src/runtime/atomic_pool.rs').read_text()
CLOCK = (ROOT / 'crates/verus-memory/irc11/worker_visits.rs').read_text()


def split(text, needle):
    if text.count(needle) != 1:
        raise ValueError(f"expected exactly one {needle}")
    return text.split(needle)


def substitute(text, old, new):
    return new.join(split(text, old))


def check_visits(source):
    compact = re.sub(r'\s+', '', re.sub(r'//[^\n]*', '', source))
    for fragment in [
        'for _ in 0..self.lanes.len() { let lane = *next; *next = advance(lane, self.lanes.len());'
        'if let Some(id) = self.lanes[lane].ready.try_pop() {',
        'for _ in 0..pool.len() {let (victim, first) = *next;'
        '*next = next_victim(victim, first, pool.len(), pool[id].lanes.len());'
        'if victim == id {continue;}',
        'for step in 0..source.lanes.len() {let i = probe_lane(first, step);'
        'let lane = &source.lanes[i];if !lane.ready.has_movable() {continue;}'
        'let lease = pool[id].claim()?;let claim = if step == 0 {'
        'lane.ready.try_steal_oldest()} else {lane.ready.try_steal()};',
    ]:
        split(compact, re.sub(r'\s+', '', fragment))


def project():
    check_visits(SOURCE)
    body = split(SOURCE, 'while !owner.0.closed() {')[1]
    before, admission = split(body, 'if executor.available() > 0 {')
    if before.strip():
        raise ValueError('unexpected steps before admission')
    preferred, rest = split(admission, 'let job = preferred.or_else(|| {')
    fallback, rest = split(rest, '});\n            let Ok(job) = accept_claim(')
    middle, rest = split(rest, 'if executor.try_tick() {')
    tick = split(rest.split('}', 1)[0], 'continue;')[0]
    middle = re.sub(r'if armed \{[^{}]*\}', '', middle)
    if re.search(r'\b(turns|warm|draining|lane|victim|continue)\b', middle):
        raise ValueError('unexpected clock/cursor update before tick')

    preferred = substitute(preferred, 'pool.len()', 'pool_size')
    preferred = substitute(preferred, 'steal(pool, id, &mut victim)', 'attempt(&mut remote_seen,first)')
    fallback = substitute(fallback, 'owner.0.published.load(Ordering::Acquire)', 'published')
    fallback = substitute(fallback, 'owner.0.published.store(false, Ordering::Relaxed);', '')
    fallback = substitute(fallback, 'owner.0.pop(&mut lane)', 'attempt(local_seen,local_job)')
    fallback = substitute(fallback, 'steal(pool, id, &mut victim)', 'attempt(remote_seen,remote_job)')
    fallback = re.sub(r'\bdraining\b', '*draining', fallback)

    clock = 'verus! {' + CLOCK.split('verus! {', 1)[1].split('mod drive {', 1)[0]
    template = (SUPPORT / 'drive.rs').read_text()
    for key, val in [('CLOCK', clock), ('PREFERRED', preferred), ('FALLBACK', fallback), ('TICK', tick)]:
        template = substitute(template, '// ' + key, val)
    return template


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(dir=ROOT / '.tools') as temp:
        path = Path(temp) / 'iteration.rs'
        code = substitute(project(), '"idle_selectors.rs"', f'"{SUPPORT / "idle_selectors.rs"}"')
        path.write_text(code)
        verus = os.getenv('VERUS', '.tools/verus-x86-linux/verus')
        subprocess.run([verus, path], check=True)
        controls = [
            ('pool_size > 1 && prefer_peer(', 'pool_size > 2 && prefer_peer(', 'let next=out.2;'),
            ('if full_scan {\n', 'if false {\n', '*final(remote_seen)=='),
        ]
        for before, after, expected in controls:
            broken = substitute(code, before, after)
            path.write_text(broken)
            run = subprocess.run([verus, path], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            if not run.returncode or 'postcondition not satisfied' not in run.stdout or expected not in run.stdout:
                raise RuntimeError(f'unexpected mutation for {before}\n{run.stdout}')
            print(f'Rejected mutation of {before}')
