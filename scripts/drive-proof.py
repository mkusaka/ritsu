#!/usr/bin/env python3
"""Read the live atomic admission branches into the worker service proof."""
import os
import re
import runpy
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


def check_tickets():
    """Fail closed when the production dispatch cuts leave the checked protocol."""
    helpers = runpy.run_path(str(ROOT / "scripts/observer-cuts.py"))
    exact = helpers["exact"]
    compact = helpers["compact"]
    source = compact((ROOT / "crates/ritsu/src/ticket_executor.rs").read_text())

    def check(ticket):
        exact(ticket, "impl Wake for Signal", """
            fn wake(self: Arc<Self>) { self.wake_by_ref() }
            fn wake_by_ref(self: &Arc<Self>) { self.notify(); }
        """)
        exact(ticket, "fn notify(", """
            if !self.gate.claim() {
                return;
            }
            self.publish_claim();
        """)
        exact(ticket, "fn publish_claim(", """
            match self.block[self.offset as usize].try_send(self.slot) {
                Ok(()) => {
                    self.block.mark(self.offset);
                    #[cfg(feature = "diagnostics")]
                    crate::diagnostics::TICKET_POSTS.fetch_add(1, Ordering::Relaxed);
                    self.owner.unpark();
                }
                Err(SendError::Closed(_)) => {}
                Err(SendError::Full(_)) => unreachable!("one ticket per occupied slot"),
            }
        """)
        exact(ticket, "fn abort(", """
            request_abort(&self.0.aborted);
            self.0.wake_by_ref();
        """)
        exact(ticket, "fn begin(", """
            if let Some(signal) = selected_route(routed, embedded) {
                signal.gate.begin();
                return can_poll(&signal.aborted).then(|| Waker::from(signal.clone()));
            }
            let Self::Inline(job) = self else {
                unreachable!("pinned job requires a route")
            };
            let signal = job.signal();
            signal.gate.begin();
            can_poll(&signal.aborted).then(|| job.waker())
        """)
        exact(ticket, "impl Drop for PollGuard", """
            fn drop(&mut self) {
                let slot = &mut self.owner.slots[self.id];
                if let Some(job) = take_job(&mut slot.job, self.pending) {
                    #[cfg(feature = "diagnostics")]
                    crate::diagnostics::TICKET_RETIREMENTS.fetch_add(1, Ordering::Relaxed);
                    slot.draining = job.signal(&slot.routed, slot.embedded).gate.retire();
                    finish_slot(
                        self.id,
                        slot.draining,
                        &mut self.owner.live,
                        &mut self.owner.free,
                    );
                    if !slot.draining {
                        release_region(self.owner.shards.occupied(self.id));
                    }
                    if thread::panicking() {
                        drop(unwind_route(&mut slot.routed, slot.embedded));
                        let _ = crate::blocking::isolated(|| drop(job));
                    }
                }
            }
        """)
        exact(ticket, "fn try_tick(", """
            let Some(id) = self.next_ticket() else {
                return false;
            };
            let slot = &mut self.slots[id];
            if discard_stale(id, &mut slot.draining, &mut self.free) {
                release_region(self.shards.occupied(id));
                return true;
            }
            let mut guard = PollGuard {
                owner: self,
                id,
                pending: false,
            };
            let slot = &mut guard.owner.slots[id];
            let job = slot.job.as_mut().expect("ticket must have an owner");
            if let Some(waker) = job.begin(&slot.routed, slot.embedded) {
                if crate::coop::scoped(|| job.poll(&mut Context::from_waker(&waker))).is_pending() {
                    guard.pending = true;
                }
            }
            true
        """)
        exact(ticket, "impl Drop for TicketExecutor", """
            fn drop(&mut self) {
                self.shards.close();
                for slot in &self.slots {
                    if let Some(job) = &slot.job {
                        job.signal(&slot.routed, slot.embedded).gate.retire();
                    }
                }
                crate::primitives::run_batch(self.slots.iter_mut().filter_map(|s| s.job.take()), drop);
            }
        """)

    check(source)
    for before, after in [
        ("request_abort(&self.0.aborted);", ""),
        ("if !self.gate.claim()", "if self.gate.claim()"),
        ("slot.draining = job.signal(&slot.routed, slot.embedded).gate.retire()", "slot.draining = false"),
        ("guard.pending = true;", "guard.pending = false;"),
        ("if !slot.draining {", "if slot.draining {"),
    ]:
        altered = substitute(source, compact(before), compact(after))
        try:
            check(altered)
        except ValueError:
            continue
        raise ValueError(f"ticket drift escaped detection at {before}")


def check_visits(source):
    compact = re.sub(r'\s+', '', re.sub(r'//[^\n]*', '', source))
    for fragment in [
        # Unmarked lanes hold no published job, so skipping them only
        # shortens the visit bound.
        'for _ in 0..self.lanes.len() { let lane = self.work.next(*next)?;'
        '*next = advance(lane, self.lanes.len()); let ready = &self.lanes[lane].ready;'
        'if let Some(id) = ready.try_pop() {',
        'for _ in 0..pool.len() {let (victim, first) = *next;'
        '*next = next_victim(victim, first, pool.len(), pool[id].lanes.len());'
        'if victim == id {continue;}',
        'for step in 0..source.lanes.len() {let i = probe_lane(first, step);'
        'let lane = &source.lanes[i];if !lane.ready.has_movable() {continue;}'
        'let lease = pool[id].claim()?;let claim = if step == 0 {'
        'lane.ready.try_steal_oldest()} else {lane.ready.try_steal()};',
    ]:
        split(compact, re.sub(r'\s+', '', fragment))


def check_sleeper(helpers, runtime):
    """Pin the two ways to sleep.

    Without a driver, park and pass are exactly thread::park and nothing, so
    the token of the proof is the thread's. With a driver the token belongs to
    the poller, which only the worker loop holds. No callback can consume it,
    so callbacks that run in pass or park need no restoration.
    """
    compact, exact = helpers['compact'], helpers['exact']
    sleeper = compact((runtime / 'sleeper.rs').read_text())
    exact(sleeper, 'fn unpark(', """
        match self {
            Self::Thread(thread) => thread.unpark(),
            Self::Driver(parker) => parker.unpark(),
        }
    """)
    exact(sleeper, 'fn park(', """
        match &mut self.poller {
            Some(poller) => poller.park(),
            None => thread::park(),
        }
    """)
    exact(sleeper, 'fn pass(', """
        self.poller.as_mut().is_some_and(Poller::turn)
    """)
    split(sleeper, 'structSleeper{poller:Option<Poller>,_attending:Attending,}')
    # The only consumers of a private token.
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


def project_ticket_park(helpers, runtime, template):
    """Check that neither callback path can reach the ticket worker park."""
    compact, body = helpers['compact'], helpers['body']
    inbox = compact(runtime.with_suffix('.rs').read_text())
    ticket = compact((runtime / 'ticket_pool.rs').read_text())
    split(body(inbox, 'fn steal('),
          'drop((src,dst));local.vacancy.released();remote.pinned.offered();returnSome(entry);')
    _, tail = split(body(inbox, 'fn dispatch('), compact("""
        let job = if scan {pool.unwrap().steal(id)} else {job};
    """))
    guard, decision = split(tail, 'matchjob{Some(entry)=>Dispatch::Admit(entry,')
    guard = substitute(guard, 'owner.0.lock().unwrap().closed', 'closed')
    guard = substitute(guard, 'ifscan', 'if scan')
    guard = substitute(guard, 'returnDispatch::Stop;', 'return Err(job);')
    template = substitute(template, '// TRANSFER_GUARD', guard)
    choice, rest = split(decision, '),None=>Dispatch::Wait,}')
    if rest:
        raise ValueError('unexpected work after dispatch')
    _, ending = split(body(ticket, 'fn drive('), compact("""
        if signal.take() || rescan {
            rescan = false;
            match dispatch(&owner, id, Some(&pool), &waiter, executor.available() != 0) {
                Dispatch::Stop => break,
                Dispatch::Wait => {}
                Dispatch::Admit(entry, more) => {
                    assert!(match entry.job {
                        super::Submission::Separate(job) =>
                            executor.try_spawn_pinned(Box::into_pin(job)),
                        super::Submission::Inline(job) => executor.try_spawn_inline(job),
                    });
                    rescan = more;
                }
            }
        }
    """))
    callback, ending = split(ending, compact("""
        let saturated = executor.available() == 0;
    """))
    callback = substitute(callback, 'ifsleeper.pass()', 'if served')
    callback = substitute(callback, 'owner.0.lock().unwrap().closed', 'closed')
    callback = substitute(callback, 'break;', 'return false;')
    template = substitute(template, '// LOCKED_CALLBACK', callback)
    if not ending.endswith('}'):
        raise ValueError('unexpected end of ticket drive loop')
    steps = substitute(ending[:-1], 'ifexecutor.try_tick()', 'if tick')
    steps = substitute(steps, 'executor.available()!=0', 'open_after')
    steps = substitute(steps, 'continue;', 'return (false,rescan);')
    steps = substitute(steps, 'if!rescan{sleeper.park();}', 'if !rescan{return (true,rescan);}')
    return substitute(substitute(template, '/*MORE*/', choice), '// TICKET_PARK', steps)


def project_park():
    """Execute the ordered tail of an unsuccessful speculative lease in Verus."""
    helpers = runpy.run_path(str(ROOT / 'scripts/observer-cuts.py'))
    compact, body, exact = (helpers[k] for k in ('compact', 'body', 'exact'))
    runtime = ROOT / 'crates/ritsu/src/runtime'
    limit, countdown = check_sleeper(helpers, runtime)
    idle = compact((runtime / 'idle.rs').read_text())
    seat = compact((runtime / 'seat.rs').read_text())
    source = compact(SOURCE)
    # The SC client in atomic_fleet.rs decodes this exact header byte.
    queue = compact((ROOT / 'crates/verus-memory/src/box_queue.rs').read_text())
    exact(queue, 'fn snapshot(', 'queue_atomic!(observe self.0).to_le_bytes()[7]')
    exact(queue, 'fn is_closed(', 'self.snapshot() >= 8')
    exact(source, 'fn closed(', 'self.lanes[0].ready.is_closed()')
    exact(idle, 'fn restore_token(', 'thread::current().unpark();')
    # Both offers can call a waiter. The token is restored after them.
    exact(source, 'fn released(', 'lanes.vacancy.released();lanes.pinned.offered();')
    exact(seat, 'impl Drop for Lease', """
        fn drop(&mut self) {
            let (lane, index) = locate(self.position);
            let bit = IndexQueue::release_mask(index);
            let old = self.lanes[lane].free.fetch_or(bit, LEASE_RELEASE);
            debug_assert_eq!(old & bit, 0);
            released(&self.lanes);
        }
    """)
    # A successful transfer may call user code too. It must either exit
    # or leave the armed state before installing the transferred task.
    split(body(source, 'fn drive('), compact("""
        let Ok(job) = accept_claim(job, owner.0.closed()) else {break;};
        if let Some(job) = job {
            if armed {owner.0.idle.leave(); armed = false;}
            if job.embedded() {assert!(executor.try_spawn_embedded(job));}
            else {assert!(executor.try_spawn_inline(job));}
        }}
        if armed {
            sleeper.park();
            owner.0.idle.leave();
            armed = false;
            turns = 0;
            warm = false;
            continue;
        }
    """))
    _, gate = split(body(source, 'fn drive('), 'warm=false;continue;}')
    callback, _ = split(gate, 'ifexecutor.try_tick()')
    callback = substitute(callback, 'ifsleeper.pass()', 'if served')
    callback = substitute(callback, 'owner.0.closed()', 'closed')
    callback = substitute(callback, 'break;', 'return false;')
    _, tail = split(body(source, 'fn steal('), compact("""
        if let Some(ticket) = claim {
            let mut task = source.take(restore(i, ticket));
            task.transfer(lease);
            Idle::published();
            source.signal(false);
            return Some(task);
        }
    """))
    steps, rest = split(tail, '}}None')
    if rest:
        raise ValueError('unexpected operations after speculative probes')
    steps = substitute(steps, 'drop(lease);', 'callback(&mut token,left);')
    steps = substitute(steps, 'Idle::restore_token();', 'restore(&mut token);')
    template = (SUPPORT / 'park_token.rs').read_text()
    template = substitute(template, '// ATOMIC_CALLBACK', callback)
    template = substitute(template, '/*LIMIT*/', limit)
    template = substitute(template, '// COUNTDOWN', countdown)
    template = substitute(template, '// FAILED_LEASE', steps)
    return project_ticket_park(helpers, runtime, template)


def project():
    check_tickets()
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
    fallback = substitute(fallback, 'owner.0.pop(&mut lane, reveal)', 'attempt(local_seen,local_job)')
    fallback = substitute(fallback, 'steal(pool, id, &mut victim)', 'attempt(remote_seen,remote_job)')
    fallback = re.sub(r'\bdraining\b', '*draining', fallback)

    clock = 'verus! {' + CLOCK.split('verus! {', 1)[1].split('mod drive {', 1)[0]
    template = (SUPPORT / 'drive.rs').read_text()
    for key, val in [('CLOCK', clock), ('PREFERRED', preferred), ('FALLBACK', fallback), ('TICK', tick)]:
        template = substitute(template, '// ' + key, val)
    return template + '\n' + project_park()


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(dir=ROOT / '.tools') as temp:
        path = Path(temp) / 'iteration.rs'
        code = substitute(project(), '"idle_selectors.rs"', f'"{SUPPORT / "idle_selectors.rs"}"')
        path.write_text(code)
        verus = os.getenv('VERUS', '.tools/verus-x86-linux/verus')
        subprocess.run([verus, path], check=True)
        controls = [
            ('*left=SERVICE_LIMIT;return true;', '*left=SERVICE_LIMIT;return false;',
             'served==(!vacant && (*old(left)==1 || due))'),
            ('if served&&closed{return false;} // atomic cut', 'if false{return false;} // atomic cut',
             'tick_allowed==!(served && closed)'),
            ('if scan&&job.is_some()&&closed', 'if false', 'out==if scan && job.is_some() && closed'),
            ('more||pool.is_some()', 'more', 'admitted ==> out.1'),
            ('if tick{rescan|=', 'if false{rescan|=', 'tick ==> !out.0'),
            ('callback(&mut token,left);restore(&mut token);',
             'restore(&mut token);callback(&mut token,left);', 'ensures returned_token,'),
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
