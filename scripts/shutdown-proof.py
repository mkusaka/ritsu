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
    code = change(code, '// JOIN', join)

    ring = capture(r'impl Wake for Bell \{\s*fn wake\(self: Arc<Self>\) \{\s*(.+)\s*'
                   r'self\.changed\.notify_one\(\);\s*\}\s*\}')
    ring = change(ring, 'self.rung.lock().unwrap()', 'rung')
    bell = capture(r'let mut rung = self\.rung\.lock\(\)\.unwrap\(\);\s*([\s\S]*?)\n    \}')
    waiting = capture(r'rung = match deadline\.map\(\|at\| at\.saturating_duration_since\(Instant::now\(\)\)\) \{\s*'
                      r'None => self\.changed\.wait\(rung\)\.unwrap\(\),\s*'
                      r'Some\(Duration::ZERO\) => return (false|true),\s*'
                      r'Some\(rest\) => self\.changed\.wait_timeout\(rung, rest\)\.unwrap\(\)\.0,\s*\};')
    wait = capture(r'(rung = match deadline\.map[\s\S]*?\};)')
    bell = change(bell, 'while !*rung {', 'if !*rung {')
    bell = change(bell, wait, 'return if expired {Some(' + waiting + ')} else {None};')
    bell = change(bell, '*rung = false;\n        true', '*rung = false;\n        Some(true)')
    drain = capture(r'self\.spawner\.refuse\(\);\s*let bell = Arc::new\(Bell::default\(\)\);\s*'
                    r'let waker = Waker::from\(bell\.clone\(\)\);\s*'
                    r'let mut ticket = Ticket::new\(self\.spawner\.vacancy\.clone\(\)\);\s*'
                    r'loop \{([\s\S]*?)\n        \}\n    \}')
    drain = change(drain, 'ticket.register(waker.clone());', 'registered=true;')
    drain = change(drain, 'self.spawner.vacated()', 'observe(registered,seats)')
    drain = change(drain, 'return Some(seats);', 'return Decision::Held(seats);')
    drain = change(drain, 'bell.wait(deadline)',
                   '(match check_bell(rung,expired) {Some(b)=>b,None=>return Decision::Wait})')
    drain = change(drain, 'return None;', 'return Decision::Timeout;') + 'Decision::Retry'
    stop = capture(r'let seats = self\.drain\(end\);\s*let end = deadline\(limit\);'
                   r'([\s\S]*?)self\.finish\(end\)')
    stop = change(stop, 'self.stop();', 'stopped=true;')
    stop = change(stop, 'drop(seats);', 'let result=release(seats,stopped);') + 'result'
    for key, value in [('RING', ring), ('BELL', bell), ('DRAIN', drain), ('STOP', stop)]:
        code = change(code, '// ' + key, value)
    atomic = (CRATE / 'src/runtime/atomic_pool.rs').read_text()
    match = re.search(r'pub\(super\) fn claim_all\(pool: &\[Inbox\]\) -> Option<Vec<Lease>> \{\s*'
                      r'if !pool\.iter\(\)\.all\(Inbox::vacant\) \{\s*return None;\s*\}\s*'
                      r'seal\(pool, true\);\s*let mut held = Vec::new\(\);\s*for inbox in pool \{([\s\S]*?)\n    \}\s*'
                      r'Some\(held\)\s*\}', atomic)
    if not match:
        raise ValueError("review all-seat reservation")
    claim = change(match[1], 'let before = held.len();', 'let before = prefix.len();')
    claim = change(claim, 'held.extend(std::iter::from_fn(|| inbox.claim()));',
                   'let size=before+claims.len(); let held=(prefix,claims);')
    claim = change(claim, 'held.len()', 'size')
    # Sealing stops growth, so the seats with storage are all there are.
    if re.sub(r'\s+', '', '''let growth = self.growth.lock().unwrap();
            if growth.closed || growth.sealed { return false; }''') not in re.sub(r'\s+', '', atomic):
        raise ValueError("review growth under the seal")
    claim = change(claim, 'inbox.seats()', 'capacity')
    claim = change(claim, 'seal(pool, false);', '')
    claim = change(claim, 'drop(held);', 'let returned=held; released=true;')
    claim = change(claim, 'Idle::published();', 'let published=advertise(released);')
    claim = change(claim, 'for inbox in pool {\n                inbox.signal(false);\n            }',
                   'assert(published);')
    claim = change(claim, 'return None;', 'return Err(returned);') + '\n    Ok(held)'
    code = change(code, '// CLAIM', claim)

    def extract(source, start, end):
        if source.count(start) != 1 or end not in source.split(start)[1]:
            raise ValueError(f"review {start}")
        return source.split(start)[1].split(end, 1)[0]

    remote = (ROOT / 'crates/verus-async/src/remote.rs').read_text()
    single = extract(remote, 'fn release_live(live: &mut usize, capacity: Option<usize>) -> bool {', '\n            }')
    steps = (CRATE / 'src/runtime/return_steps.rs').read_text()
    apply = extract(steps, 'fn apply_returns(live: &mut usize, count: usize) {', '\n            }')
    runtime = (CRATE / 'src/runtime.rs').read_text()
    locked = extract(runtime, 'let mut held = Vec::with_capacity(self.shards.len());\n'
                     '        for shard in self.shards.iter() {', '\n        }\n        Some(Vacated::default())')
    locked = change(locked, 'let mut inbox = shard.lock().unwrap();', 'let mut inbox=Guard{live:rows[i].0};')
    locked = change(locked, 'shard.returns.drain(&mut inbox.live);', 'apply_returns(&mut inbox.live,rows[i].1);')
    locked = change(locked, 'return None;', 'assert(rows@[i as int].0!=rows@[i as int].1); return false;')
    code = change(code, '// SINGLE', single)
    code = change(code, '// APPLY', apply)
    return change(code, '// LOCKED', locked)


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(dir=ROOT / '.tools') as temp:
        path = Path(temp) / 'shutdown.rs'
        code = project()
        path.write_text(code)
        verus = os.getenv('VERUS', '.tools/verus-x86-linux/verus')
        subprocess.run([verus, path], check=True)
        for before, after, target, failure in [
            ('held.push(inbox);', '', 'locked_scan', 'invariant not satisfied'),
            ('size - before != capacity', 'size - before > capacity', 'claim_step', 'postcondition not satisfied'),
            ('released=true;', '', 'claim_step', 'precondition not satisfied'),
            ('registered=true;', '', 'drain_cut', 'precondition not satisfied'),
            ('stopped=true;', '', 'finish_drain', 'precondition not satisfied'),
            ('*rung = true;', '*rung = false;', 'ring', 'postcondition not satisfied'),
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
