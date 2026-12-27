#!/usr/bin/env python3
"""Check the admission guard of a worker and the turns of its I/O driver."""
import os
import re
import runpy
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SUPPORT = ROOT / 'crates/ritsu/proofs/support'


def split(text, needle):
    if text.count(needle) != 1:
        raise ValueError(f"expected exactly one {needle}")
    return text.split(needle)


def substitute(text, old, new):
    return new.join(split(text, old))


def poller_turn(helpers):
    """Pin the poller turn and return its limit and body.

    A park or turn of the poller is the only consumer of its token.
    """
    compact, exact = helpers['compact'], helpers['exact']
    worker = compact((ROOT / 'crates/ritsu/src/io/worker.rs').read_text())
    exact(worker, 'fn turn(', """
        if self.driver.queue.idle() {
            return false;
        }
        self.left -= 1;
        if self.left == 0 || self.due() {
            self.serve(false);
            return true;
        }
        false
    """)
    # Both services restart the clock that makes a turn due.
    exact(worker, 'fn due(', 'self.seen.elapsed() >= PATIENCE')
    split(worker, 'queue.wait(&mutself.events,Some(Duration::ZERO))};self.seen=Instant::now();ifsleep{')
    split(worker, 'token.prepare()')
    # After a sleep in the queue, and after one beside it.
    if worker.count('token.resume();') != 2:
        raise ValueError('review the consumers of a private token')
    split(worker, 'events:Events::with_capacity(256),left:TURNS,seen:Instant::now(),')
    split(worker, 'if!token.prepare(){self.turn();return;}')
    split(worker, 'self.serve(true);')
    limit = re.search(r'constTURNS:u8=(\d+);', worker)
    if not limit or not helpers['body'](worker, 'fn serve(').startswith('self.left=TURNS;'):
        raise ValueError('unexpected reactor service reset')
    countdown = helpers['body'](worker, 'fn turn(')
    countdown = substitute(countdown, 'ifself.driver.queue.idle(){returnfalse;}', 'if vacant {return false;}')
    countdown = substitute(countdown, 'ifself.left', 'if self.left')
    countdown = substitute(countdown, 'self.serve(false);', '*left=SERVICE_LIMIT;')
    countdown = substitute(countdown, 'self.due()', 'due')
    countdown = substitute(countdown, 'returntrue;', 'return true;')
    return limit[1], countdown.replace('self.left', '*left')


def project():
    helpers = runpy.run_path(str(ROOT / 'scripts/observer-cuts.py'))
    compact, body, exact = (helpers[k] for k in ('compact', 'body', 'exact'))
    limit, countdown = poller_turn(helpers)
    runtime = compact((ROOT / 'crates/ritsu/src/runtime.rs').read_text())
    split(body(runtime, 'fn steal('),
          'drop((src,dst));local.vacancy.released();remote.pinned.offered();returnSome(entry);')
    _, tail = split(body(runtime, 'fn dispatch('), compact("""
        let job = if scan {pool.unwrap().steal(id)} else {job};
    """))
    guard, decision = split(tail, 'matchjob{Some(entry)=>Dispatch::Admit(entry,')
    guard = substitute(guard, 'owner.0.lock().unwrap().closed', 'closed')
    guard = substitute(guard, 'ifscan', 'if scan')
    guard = substitute(guard, 'returnDispatch::Stop;', 'return Err(job);')
    choice, rest = split(decision, '),None=>Dispatch::Wait,}')
    if rest:
        raise ValueError('unexpected work after dispatch')
    exact(runtime, 'fn drive(', """
        let executor = LocalExecutor::with_driver(driver);
        let admit = poll_fn(|cx| {
            match dispatch(&owner, id, pool.as_ref(), cx.waker()) {
                Dispatch::Stop => return Poll::Ready(()),
                Dispatch::Wait => {}
                Dispatch::Admit(entry, rescan) => {
                    executor.admit(Box::into_pin(entry.job));
                    if rescan { cx.waker().wake_by_ref(); }
                }
            }
            Poll::Pending
        });
        executor.run_until_stopped(admit, 0, || owner.0.lock().unwrap().closed);
    """)
    template = (SUPPORT / 'drive.rs').read_text()
    for key, value in [('// TRANSFER_GUARD', guard), ('/*MORE*/', choice),
                       ('/*LIMIT*/', limit), ('// COUNTDOWN', countdown)]:
        template = substitute(template, key, value)
    return template


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(dir=ROOT / '.tools') as temp:
        path = Path(temp) / 'drive.rs'
        code = project()
        path.write_text(code)
        verus = os.getenv('VERUS', '.tools/verus-x86-linux/verus')
        subprocess.run([verus, path], check=True)
        controls = [
            ('*left=SERVICE_LIMIT;return true;', '*left=SERVICE_LIMIT;return false;',
             'served==(!vacant && (*old(left)==1 || due))'),
            ('if scan&&job.is_some()&&closed', 'if false', 'out==if scan && job.is_some() && closed'),
            ('more||pool.is_some()', 'more', 'rescan==(more || pool.is_some())'),
        ]
        for before, after, expected in controls:
            broken = substitute(code, before, after)
            path.write_text(broken)
            run = subprocess.run([verus, path], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            if not run.returncode or 'postcondition not satisfied' not in run.stdout or expected not in run.stdout:
                raise RuntimeError(f'unexpected mutation for {before}\n{run.stdout}')
            print(f'Rejected mutation of {before}')
