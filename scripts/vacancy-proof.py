#!/usr/bin/env python3
"""Check admission wait edits, fence placement and payload transfer."""
import os
import re
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CRATE = ROOT / 'crates/ritsu'
RUNTIME = CRATE / 'src/runtime'
QUEUE = (RUNTIME / 'vacancy.rs').read_text()
ERROR = (RUNTIME / 'spawn_error.rs').read_text()
SPAWN = RUNTIME.with_suffix('.rs').read_text()
TEMPLATE = (CRATE / 'proofs/vacancy.rs').read_text()
MAP_PATH = RUNTIME / 'vacancy_map.rs'
MAP_MODULE = f'#[path = "{MAP_PATH}"] mod vacancy_map;'


def include(path):
    # run-proofs.py tracks files opened by Python. The verifier opens
    # these includes from a generated root outside the static input graph.
    if not path.read_bytes().strip():
        raise ValueError(f'empty verification input: {path}')
    return f'include!("{path}");'


def split(text, marker):
    if text.count(marker) != 1:
        raise ValueError(f'expected exactly one {marker}')
    return text.split(marker)


def change(text, before, after):
    return after.join(split(text, before))


def body(text, start, end):
    return split(text, start)[1].split(end, 1)[0]


def check(text, *snippets):
    compact = re.sub(r'\s+', '', re.sub(r'//[^\n]*', '', text))
    for snippet in snippets:
        split(compact, re.sub(r'\s+', '', snippet))


def mutex_offer():
    code = body(SPAWN, '    fn submit<F, O: Observer>(', '\n    }')
    code = body(code, 'let mut inbox = shard.lock().unwrap();', 'drop(inbox);')
    guards, construct = split(code, 'let reservation = Reservation(Arc::downgrade(shard));')
    construct, publish = split(construct, 'admit_live(&mut inbox.live);')
    check(construct, 'let (result,join)=reply::pair(); let job=Box::new(Submitted'
          '{payload:Some(future),reservation:Some(reservation),result,});')
    guards = change(guards, 'if inbox.refusing || inbox.closed {\n                continue;',
                    'if inbox.refusing || inbox.closed {\n'
                    '                return (Err(SpawnError{kind:SpawnErrorKind::Closed,future}),None);')
    guards = change(guards, 'shard.returns.drain(&mut inbox.live);',
                    'live::apply_returns(&mut inbox.live,returned);')
    guards = change(guards, 'self.capacity', 'capacity')
    guards = change(guards, 'kind = SpawnErrorKind::Full;\n                continue;',
                    'return (Err(SpawnError{kind:SpawnErrorKind::Full,future}),None);')
    publish = change(publish, 'inbox.queue.push_back(Entry { movable, job }, movable);',
                     'inbox.queue.push((movable,job,join));')
    publish = change(publish, 'if let Some(dir) = &self.directory {', 'if directory {')
    publish = change(publish, 'dir.work.set(id);', 'inbox.work=true;')
    publish = change(publish, 'dir.idle.clear(id);', 'inbox.idle=false;')
    return guards + 'let job=future; live::admit_live(&mut inbox.live);' + publish + '(Ok(join),waiter)'


def mutex_dispatch(empty=False):
    code = body(SPAWN, '\nfn dispatch(', '\n}')
    code = body(code, 'let mut inbox = owner.0.lock().unwrap();', 'drop(inbox);')
    code = change(code, 'return Dispatch::Stop;', 'return (None,false,true);')
    code = change(code, 'inbox.waiter.get_or_insert_with(|| waiter.clone());',
                  'if inbox.waiter.is_none() {inbox.waiter=Some(waiter);}')
    code = change(code, 'inbox.queue.pop_front()', 'Some(inbox.queue.remove(0))')
    code = change(code, '!inbox.queue.is_empty()', 'inbox.queue.len()>0')
    code = change(code, 'let mut scan = false;', '')
    code = change(code, 'if let Some(pool) = pool {', 'if directory {')
    code = change(code, 'let dir = pool.directory.as_ref().unwrap();', '')
    code = change(code, 'job.as_ref().is_some_and(|e| e.movable)', 'job.as_ref().unwrap().0')
    code = change(code, 'dir.work.clear(id);', 'inbox.work=false;')
    if empty:
        code = change(code, 'return (None,false,true);', 'return (pending,false,true);')
        code = change(code, 'let job = Some(inbox.queue.remove(0));',
                      'let job:Option<(bool,F,u64)>=None;')
        code = change(code, 'job.as_ref().unwrap().0', 'job.is_some() && job.as_ref().unwrap().0')
        code = change(code, 'if job.is_none() && owner.0.returns.can_scan(&mut inbox.live, pool.capacity) {',
                      'assert(job.is_none());'
                      'let (after,space)=crate::live::recheck(pending,&mut inbox.live,cap,Ghost(n));'
                      'pending=after; if space {')
        code = change(code, 'dir.idle.set(id);', 'inbox.idle=true;')
        return 'let mut scan=false;' + code + '(pending,scan,false)'
    # This client has a nonempty owner queue, so short circuit the scan.
    code = change(code, 'if job.is_none() && owner.0.returns.can_scan(&mut inbox.live, pool.capacity) {\n'
                  '            dir.idle.set(id);\n            scan = true;\n        }',
                  'assert(job.is_some());')
    return code + '(job,more,false)'


def steal_entry():
    code = body(SPAWN, 'fn steal(&self, id: usize) -> Option<Entry> {', '\n    }')
    check(code, 'if id<victim {(local.lock().unwrap(),remote.lock().unwrap())}'
          'else {let src=remote.lock().unwrap();(local.lock().unwrap(),src)}')
    code = body(code, 'local.returns.drain(&mut dst.live);', 'drop((src, dst));')
    code = change(code, 'self.capacity', 'cap')
    code = change(code, '!dst.queue.is_empty()', 'dst.queue.len()!=0')
    code = change(code, 'break;', 'return None;')
    code = change(code, 'if let Some(mut entry) = src.queue.steal() {',
                  'let entry=src.queue.remove(at);')
    code = change(code, 'entry.job.reservation().0 = Arc::downgrade(local);', 'let binding=id;')
    code = change(code, 'dir.work.clear(victim);', 'src.work=false;')
    code = change(code, 'dir.idle.clear(id);', 'dst.idle=false;')
    return 'crate::live::apply_returns(&mut dst.live,returned);' + code + 'return Some((entry,binding));} None'


def callback_stop():
    executor = (CRATE / 'src/executor.rs').read_text()
    loop = body(executor, 'fn run_until_stopped<F: Future>(', '\n    }')
    check(loop, 'let mut look = || poller.as_mut().is_some_and(|poller| poller.turn());')
    guard = body(loop, 'return value;', 'self.step(||')
    guard = re.sub(r'\s+', '', re.sub(r'//[^\n]*', '', guard))
    if not guard.startswith('}'):
        raise ValueError('unexpected work after ready')
    guard = change(guard[1:], 'look()', 'served')
    guard = change(guard, 'stopped()', 'closed')
    guard = change(guard, 'break;', 'return false;')
    if not guard.endswith('}}'):
        raise ValueError('root repoll is no longer before local dispatch')
    check(SPAWN, 'executor.run_until_stopped(admit, 0, || owner.0.lock().unwrap().closed);',
          'Dispatch::Stop => return Poll::Ready(()),')
    dispatch = body(SPAWN, '\nfn dispatch(', '\n}')
    retry = body(dispatch, 'let mut inbox = owner.0.lock().unwrap();', 'inbox.waiter.get_or_insert_with')
    retry = change(retry, 'inbox.closed', 'closed')
    retry = change(retry, 'return Dispatch::Stop;', 'return true;')
    return guard[:-1] + retry + 'false'


def root_publish():
    executor = (CRATE / 'src/executor.rs').read_text()
    wake = body(executor, 'impl Wake for Queue {', '\n}')
    check(wake, 'fn wake(self: Arc<Self>) { self.wake_by_ref(); }')
    check(executor,
          'let waker = Waker::from(self.queue.clone()); let mut cx = Context::from_waker(&waker);',
          'if self.update(update) { self.notify(); }',
          'if let Some(parker) = &self.parker { return parker.unpark(); } self.available.notify_one();',
          'let (turn, next) = next_turn(ready.root, &mut ready.tasks);'
          'match turn { Turn::Root => { ready.root = false; return Dispatch::Root; }',
          'if recheck(misses, ready.root, !matches!(ready.tasks.len(), 0)) { continue; }',
          'let (_, next) = next_turn(false, &mut self.queue.ready.lock().unwrap().tasks);'
          'let Some(signal) = next else {return false;};self.dispatch(signal, look);true',
          'if !(look() && stopped()) { break; } } self.step(|| { look(); });')
    check(executor,
          'let slot = &mut registry.slots[signal.id];'
          'let same = slot.as_ref().is_some_and(|job| Arc::ptr_eq(&job.signal, &signal));'
          'let Some(job) = take_job(slot, same) else { drop(registry); return look(); };job',
          'if signal.apply(Event::Begin) == Effect::Poll {',
          'let result = crate::coop::scoped(|| job.future.as_mut().poll(&mut cx)); look();',
          'let (next, effect, enqueue) = apply(*state, event); *state = next;'
          'if enqueue { if let Some(owner) = self.queue.upgrade() {'
          'if owner.update(|q| enqueue_task(&mut q.tasks, self.clone())) {',
          'let effect = job.signal.apply(Event::Pending);'
          'let discarded = finish_pending(&mut self.jobs.borrow_mut().slots[lease.index], job, effect);'
          'drop(discarded);',
          'release_index(&slots[self.index], free, self.index);',
          'Poll::Ready(()) => { job.signal.apply(Event::Ready); }',
          'fn reserve(&mut self) -> usize { dispatch_steps::reserve_index(&mut self.slots, &mut self.free) }',
          'let id = registry.reserve(); let parts = self.recycler.acquire(id, &self.queue);',
          'dispatch_steps::install_job(&mut registry.slots[id], job); drop(registry); self.queue.enqueue(signal.clone());',
          'let id = registry.reserve(); let signal = Arc::new(Signal { id, state: Mutex::new(State::Queued),'
          'queue: Arc::downgrade(&self.queue), }); let job = Job { signal: signal.clone(), future, };'
          'dispatch_steps::install_job(&mut registry.slots[id], job); drop(registry); self.queue.enqueue(signal);',
          'let mut state = self.signal.state.lock().unwrap(); *state = retire(*state);')
    check(SPAWN, 'match dispatch(&owner, id, pool.as_ref(), cx.waker()) {')
    check((CRATE / 'src/dispatch_steps.rs').read_text(),
          'let turn = self::choose(root, !matches!(tasks.len(), 0));',
          'match free.pop() { Some(id) => id, None => { slots.push(None); slots.len() - 1 } }')
    assign = body(wake, 'self.publish(|ready| ', ');')
    update = body(executor, 'fn update(&self, update: impl FnOnce(&mut Ready)) -> bool {', '\n    }')
    update = body(update, 'let mut ready = self.ready.lock().unwrap();', '#[cfg(all(test, target_os')
    update = change(update, 'update(&mut ready);', assign + ';')
    return change(update, 'self.announced.store(true, Ordering::Relaxed);', 'ready.hint=true;') + 'parked'


def root_modules():
    modules = []
    for name in ('hint_steps', 'root_probe', 'turn'):
        path = CRATE / f'src/{name}.rs'
        if not path.read_bytes().strip():
            raise ValueError(f'empty executor dependency: {path}')
        modules.append(f'#[path = "{path}"] mod {name};')
    return '\n'.join(modules)


def lifecycle_client(proofs):
    # Share the active fleet's enums and spec transition. Preserve all
    # executable bodies and contracts from the ordinary lifecycle check.
    code = (proofs / 'executable.rs').read_text()
    code = change(code, 'include!("../src/machine.rs");', 'use super::{State,Effect,Event};')
    code = change(code, '            $s\n            $e\n            $a\n', '')
    code = change(code, '-> (State, Effect) $body\n',
                  '-> (State, Effect) {super::step($state,$event)}\n')
    return 'mod lifecycle {\n' + code + '\n}'


def fleet_bridge():
    proofs = ROOT / 'crates/verus-async/proofs'
    fleet = (proofs / 'fleet.rs').read_text()
    fleet = change(fleet, 'include!("stealing.rs");', include(proofs / 'stealing.rs'))
    client = (CRATE / 'proofs/support/locked_fleet.rs').read_text()
    client = change(client, '// STEAL_ENTRY', steal_entry())
    client = change(client, '// EMPTY_DISPATCH', mutex_dispatch(empty=True))
    client = change(client, '// ROOT_PUBLISH', root_publish())
    client = change(client, '// CALLBACK_STOP', callback_stop())
    client = change(client, '// LIFECYCLE_CLIENT', lifecycle_client(proofs))
    signal = (CRATE / 'src/executor.rs').read_text()
    transition = body(signal, 'fn transition(self: &Arc<Self>, event: Event)', '\n    }')
    cut = body(transition, 'let mut state = self.state.lock().unwrap();', 'if let Some(owner)')
    cut = change(cut, 'apply(*state, event)', 'lifecycle::apply(*state, event)')
    enqueue = body(transition, 'if owner.update(|q| ', ') {')
    enqueue = change(enqueue, 'enqueue_task(&mut q.tasks, self.clone())',
                     'dispatch_steps::enqueue_task(tasks, id)')
    client = change(client, '// SIGNAL_COMMIT', cut + enqueue + ';} effect')
    dispatch = CRATE / 'src/dispatch_steps.rs'
    client = change(client, '// DISPATCH_MODULE', f'#[path = "{dispatch}"] mod dispatch_steps;')
    release = body(SPAWN, 'let shard = self.0.upgrade()?;', 'Some(Freed(shard))')
    release = change(release, 'if shard.returns.publish() {', 'if asked {')
    release = change(release, 'shard.lock().unwrap().waiter.take()', 'inbox.waiter.take()')
    release = change(release, 'waker.wake();', 'return Some(waker);')
    client = change(client, '// WAKE_OWNER', release + 'None')
    publish = body(SPAWN, '    fn submit<F, O: Observer>(', '\n    }')
    publish = body(publish, 'let waiter = inbox.waiter.take();', 'return Ok(join);')
    offer, peer = split(publish, 'if movable {')
    offer = change(offer, 'drop(inbox);', '')
    offer = change(offer, 'waker.wake();', 'return (Some(waker),false);')
    client = change(client, '// WAKE_OFFER', 'let waiter=inbox.waiter.take();' + offer + '(None,false)')
    peer = body(peer, 'if dir.idle.clear(peer) {', '\n                    }')
    peer = change(peer, 'self.shards[peer].lock().unwrap()', 'inbox')
    peer = change(peer, 'waker.wake();\n                            break;', 'return (Some(waker),true);')
    client = change(client, '// WAKE_PEER', 'if cleared {' + peer + '}(None,false)')
    stop = body(SPAWN, '\nfn close(shard: &Shard) {', '\n}')
    stop = body(stop, 'let mut inbox = shard.lock().unwrap();', '\n    };')
    client = change(client, '// STOP_ENTRY', stop)
    query = body(SPAWN, 'pub fn outstanding_on(&self, worker: usize) -> Option<usize> {', '\n    }')
    check(query, 'let shard=self.shards.get(worker)?;let mut inbox=shard.lock().unwrap();'
          'shard.returns.drain(&mut inbox.live);Some(inbox.live)')
    read = split(query, 'let mut inbox = shard.lock().unwrap();')[1]
    read = change(read, 'shard.returns.drain(&mut inbox.live);',
                  'let cleared=pending.drain(&mut inbox.live,Ghost(n));')
    client = change(client, '// READ_ENTRY', change(read, 'Some(inbox.live)', '(cleared,Some(inbox.live))'))
    owner = body(SPAWN, 'impl Drop for Owner {', '\n}')
    check(owner, 'close(&self.0); self.0.vacancy.closed(); self.0.pinned.closed();',
          'let discarded=std::mem::take(&mut self.0.lock().unwrap().queue);drop(discarded);')
    detached = body(owner, 'let discarded = ', 'drop(discarded);')
    detached = change(detached, 'std::mem::take(&mut self.0.lock().unwrap().queue);',
                      'let mut discarded=Vec::new(); std::mem::swap(&mut inbox.queue,&mut discarded);')
    client = change(client, '// DETACH_ENTRY', detached)
    fleet = change(fleet, 'include!("remote.rs");', include(proofs / 'remote.rs') + '\n' + client)
    return '\nmod fleet {\n' + fleet + '\n}\n'


def terminal_client():
    # Reuse the exact cleanup bodies and their existing payload contracts.
    # The linked client imports only the default worker path.
    proof = (CRATE / 'proofs/panic_payload.rs').read_text()
    helpers = (CRATE / 'proofs/shared/cleanup.rs').read_text()
    checked = 'macro_rules! checked_cleanup' + body(
        helpers, 'macro_rules! checked_cleanup', 'cleanup_steps!(checked_cleanup);')
    ledger = 'verus! {\nstruct Panics' + body(
        proof, 'verus! {\nstruct Panics', 'panic_steps!(checked_panics);')
    sink = 'type ResultSlot' + body(proof, 'type ResultSlot', 'spec fn selected')
    selected = 'spec fn selected' + body(proof, 'spec fn selected', 'fn evaluate')
    client = (CRATE / 'proofs/support/terminal_reply.rs').read_text()
    client = change(client, '// CLIENT_PANICS',
                    include(RUNTIME / 'cleanup_steps.rs') + '\n'
                    + checked + 'cleanup_steps!(checked_cleanup);\n'
                    + ledger + 'panic_steps!(checked_panics);')
    client = change(client, '// CLIENT_SINK', sink + selected)
    reply = (RUNTIME / 'reply.rs').read_text()
    check(reply, 'let weak=Arc::downgrade(handle);AbortHandle(Some(weak))',
          'if self.0.as_ref().is_some_and(|handle|!handle.relayed()) {'
          'let original=self.0.take().unwrap(); self.0=Some(Arc::new(Relay(original))); } self.abort_handle()',
          'if let Some(shared)=self.0.as_ref().and_then(Weak::upgrade){shared.request();}',
          'impl<T,O> Cancel for Relay<T,O>{fn request(&self){self.0.request()}}')
    probe = body(reply, 'impl<T> Future for Handle<T, Waker> {', '\n}')
    check(probe, 'let same=matches!(&pair.result,Slot::Waiting(Some(old))if old.will_wake(cx.waker()));'
          'let(keep,register)=registration_plan(&pair.result,same);if keep{return Poll::Pending;}'
          'let wake=if register{drop(pair);let wake=cx.waker().clone();'
          'pair=state.lock().unwrap();Some(wake)}else{None};'
          'let(previous,unused)=observe(&mut pair.result,wake);drop(pair);'
          'drop(release_receipt(&mut self.0,&previous));discard(unused);match previous{'
          'Slot::Waiting(observer)=>{discard(observer);Poll::Pending}'
          'Slot::Finished(result)=>Poll::Ready(result),'
          'Slot::Taken=>Poll::Ready(Err(JoinError::cancelled())),}')
    plan = 'let (keep, register)' + body(probe, 'let (keep, register)', 'if keep')
    client = change(client, '// PROBE_PLAN', change(plan, '&pair.result', 'slot'))
    observe = 'let (previous, unused)' + body(probe, 'let (previous, unused)', 'discard(unused)')
    observe = change(observe, '&mut pair.result', 'slot')
    observe = change(observe, 'drop(pair);', '')
    observe = change(observe, 'drop(release_receipt(&mut self.0, &previous));',
                     'let released=release_receipt(handle,&previous);')
    client = change(client, '// PROBE_OBSERVE', observe)
    public = (RUNTIME / 'join_error.rs').read_text()
    check(public, 'enum Reason{Cancelled,Panic(Box<Mutex<Payload>>),}',
          'self.try_into_panic().expect("the task was cancelled and has no panic payload")')
    for key, start in [
        ('ERROR_CANCELLED', 'pub(super) fn cancelled() -> Self {'),
        ('ERROR_PANIC', 'pub(crate) fn panic(payload: Payload) -> Self {'),
        ('ERROR_KIND', 'pub fn is_cancelled(&self) -> bool {'),
        ('ERROR_STATUS', 'pub fn is_panic(&self) -> bool {'),
        ('ERROR_EXTRACT', 'pub fn try_into_panic(self) -> Result<Box<dyn Any + Send>, Self> {'),
    ]:
        code = body(public, start, '\n    }')
        if key == 'ERROR_PANIC':
            code = change(code, 'Box::new(Mutex::new(payload))', 'super::Storage::create(payload)')
        if key == 'ERROR_EXTRACT':
            code = change(code, 'Ok(payload.into_inner().unwrap_or_else(PoisonError::into_inner))',
                          'let (original,shell)=payload.clear(Ghost(expected.unwrap()));'
                          'shell.reclaim();Ok(original)')
        client = change(client, '// ' + key, code)
    detach = body(reply, 'pub fn detach(mut self) {', '\n    }')
    detach = split(detach, 'let Some(handle) = self.0.take() else { return };')[1]
    detach = change(detach, 'if handle.relayed()', 'if relay.is_some()')
    detach = change(detach, 'Waker::from(Arc::new(Detached(handle.clone())))', 'relay.unwrap()')
    detach = change(detach, 'observe(&mut handle.state().lock().unwrap().result, Some(keep))',
                    'observe(slot,Some(keep))')
    detach = change(detach, 'withdraw(&mut handle.state().lock().unwrap().result)', 'withdraw(slot)')
    detach = change(detach, 'discard(previous);\n            discard(unused);', '(previous,unused)')
    detach = change(detach, 'discard(previous);', '(previous,None)')
    client = change(client, '// CLIENT_DETACH', detach)
    detached = body(reply, "impl<T: Send + 'static> std::task::Wake for Detached<T> {", '\n}')
    wake = body(detached, 'fn wake(self: Arc<Self>) {', '\n    }')
    wake = change(wake, 'withdraw(&mut self.0.state().lock().unwrap().result)', 'withdraw(slot)')
    client = change(client, '// CLIENT_WAKE_DETACHED', change(wake, 'discard(result);', 'result'))
    submit = split(SPAWN, 'impl<F: Future, O: Observer> Future for Submitted<F, O> {')[1]
    poll = body(submit, 'let future = this.payload.as_mut().as_pin_mut().unwrap();',
                'self.settle(panics, value);')
    poll = change(poll, 'Panics::default()', 'Panics{caught:false,reported:None,later:None}')
    poll = change(poll, 'caught(|| future.poll(cx))', 'outcome')
    poll = change(poll, 'return Poll::Pending', '{assert(false);unreachable!()}')
    init, value = split(poll, 'let value = ')
    # The cancellation arm is the checked PinnedDrop call with a fresh ledger and None.
    check(SPAWN, 'if this.as_mut().project().payload.is_some(){this.settle(Panics::default(),None);}',
          'fn destroy<F>(mut payload:Pin<&mut Option<F>>)->Result<(),Payload>{caught(||payload.set(None))}',
          'fn reason(&mut self)->JoinError{self.take_reason().map_or_else(JoinError::cancelled,JoinError::panic)}',
          'fn discard<T>(value:T){let _=isolated(||drop(value));}')
    poll = init + 'let value=match observed {Some(outcome)=>{' + value.strip().removesuffix(';') \
        + '},None=>None};'
    client = change(client, '// CLIENT_POLL', poll)
    settle = body(SPAWN, 'fn settle(self: Pin<&mut Self>, mut panics: Panics, value: Option<F::Output>) {',
                  '\n    }')
    settle = change(settle, 'let this = self.project();', '')
    check(settle, 'let clean=panics.keeps_result(destroy(this.payload));'
          'let freed=this.reservation.take().and_then(Reservation::free);'
          'let(result,rejected)=after_cleanup(outcome,Err(panics.reason()),clean);'
          'this.result.resolve(result);drop(freed);discard(rejected);discard(panics);')
    # Freed owns the two notifications and no credit. See RELEASE_LINES and CREDIT_RELEASE.
    settle = change(settle, 'drop(freed);', '')
    settle = change(settle, 'destroy(this.payload)', 'destruction')
    # The closed fleet returned the release token. Check the same
    # cleanup and error choice with no prior user poll or worker wake.
    closed = split(settle, 'this.result.resolve(result);')[0]
    closed = change(closed, 'let freed = this.reservation.take().and_then(Reservation::free);', '')
    closed = change(closed, 'let clean = panics.keeps_result(destruction);',
                    'let (body,allocation)=storage.clear(Ghost(original));'
                    'let clean=panics.keeps_result(destruction);allocation.reclaim();')
    client = change(client, '// CLOSE_SETTLE', closed)
    settle = change(settle, 'let freed = this.reservation.take().and_then(Reservation::free);',
                    'let (credit,armed)=crate::live::post(false); credit.drain(live);')
    settle = change(settle, 'this.result.resolve(result);',
                    'let ghost expected=result;let wrapped=enclose(result);'
                    'let (retired,marks,destination,received)=deliver(worker,wrapped,observer,early,late,cancelled,'
                    'Ghost(states),Ghost(events),Ghost(cap),Ghost(j),Ghost(w),Ghost(other));'
                    'let owned=recover(received,early||late,Ghost(expected));')
    settle = change(settle, 'discard(rejected);', 'let displaced=rejected;')
    settle = change(settle, 'discard(panics);', 'let secondary=panics.later;')
    return change(client, '// CLIENT_SETTLE', settle)


def with_links(code, wrong_serial=False):
    links = ROOT / 'crates/verus-memory/proofs/links.rs'
    client = (CRATE / 'proofs/support/linked_fleet.rs').read_text()
    allocation = ROOT / 'crates/verus-memory/proofs/support/raw_box.rs'
    client = change(client, '// RAW_BOX_CLIENT', include(allocation))
    receipt = ROOT / 'crates/verus-async/proofs/shared/receipt.rs'
    client = change(client, '// RECEIPT_CLIENT', include(receipt))
    client += '\n' + terminal_client()
    if wrong_serial:
        client = change(client, 'let serial=packet.2;', 'let serial=if packet.2==0 {1u64} else {0u64};')
    return change(code, 'mod execution {',
                  f'mod execution {{\nmod physical {{{include(links)}\n{client}\n}}')


def recycler_client():
    executor = (CRATE / 'src/executor.rs').read_text()
    code = (CRATE / 'proofs/support/recycler.rs').read_text()
    release = body(executor, "fn release<T: 'static>(&self, mut parts: Parts<T>) {", '\n    }')
    # The width and exclusivity answers are parameters. The exact
    # borrow scope and the empty join reset are checked before erasure.
    for before, after in [
        ('std::mem::size_of::<Join<T>>()', 'width'),
        ('self.available.borrow().len()', 'cache.len()'),
        ('let Some(join) = Rc::get_mut(&mut parts.join) else {\n            return;\n        };',
         'if !join_unique { return; }'),
        ('debug_assert!(matches!(join.get_mut(), Join::Taken));\n'
         '        *join.get_mut() = Join::Waiting(None);', 'parts.join.1=true;'),
        ('let mut cache = self.available.borrow_mut();', ''),
        ('Some((mut old, empty)) = self.deferred.take()', 'Some((old, empty)) = deferred.take()'),
        ('Arc::get_mut(&mut old).is_some()', 'prior_unique'),
        ('Arc::get_mut(&mut parts.signal).is_some()', 'current_unique'),
        ('self.deferred.set(Some((parts.signal, parts.join)));', '*deferred=Some((parts.signal, parts.join));'),
    ]:
        release = change(release, before, after)
    code = change(code, '// RETURN_BRANCH', release)
    acquire = body(executor, "fn acquire<T: 'static>(&self, id: usize, queue: &Arc<Queue>) -> Parts<T> {",
                   '\n    }')
    for before, after in [
        ('self.available.borrow_mut().pop()', 'cache.pop()'),
        ('if let Some(inner) = Arc::get_mut(&mut signal) {', 'if exclusive { let inner=&mut signal;'),
        ('*inner.state.get_mut().unwrap() = State::Queued;', 'inner.queued=true;'),
        ('erased\n                    .downcast::<RefCell<Join<T>>>()\n'
         '                    .unwrap_or_else(|_| Rc::new(RefCell::new(Join::Waiting(None))))',
         'if compatible {erased} else {(new_join,true)}'),
        ('Arc::new(Signal {\n                id,\n                state: Mutex::new(State::Queued),\n'
         '                queue: Arc::downgrade(queue),\n            })',
         'Signal {identity:new_signal,id,queued:true}'),
        ('Rc::new(RefCell::new(Join::Waiting(None)))', '(new_join,true)'),
    ]:
        acquire = change(acquire, before, after)
    code = change(code, '// ACQUIRE_BRANCH', acquire)
    # A live Sender owns one more Rc during wake_selected. Never
    # claim a successful exclusivity test during that nested poll.
    check(executor,
          'let outcome=join::finish(&mut self.0.borrow_mut(),result);',
          'Ok(Some(waker))=>crate::primitives::wake_selected(waker),',
          'impl<T> Drop for Sender<T>{fn drop(&mut self){self.finish(Err(Cancelled));}}',
          'let sender=Sender(parts.join.clone());',
          'future:Box::pin(returning(future,move|value|sender.finish(Ok(value)))),')
    poll = body(executor, "impl<T: 'static> Future for Task<T> {", '\n}')
    observe = 'let (previous, unused)' + body(poll, 'let (previous, unused)', 'let _ = isolated')
    observe = change(observe, '&mut parts.join.borrow_mut()', 'slot')
    finish = body(poll, 'Join::Finished(result) => {', 'Poll::Ready(result)')
    finish = change(finish, 'self.parts.take()', 'handle.take()')
    finish = change(finish, 'self.recycler.release(finished);',
                    'release(cache,deferred,finished,width,!nested && exclusive,prior,current);')
    remote = (ROOT / 'crates/verus-async/src/remote.rs').read_text()
    signature = 'fn withdraw<R, W>(result: &mut Slot<R, W>) -> Slot<R, W>'
    withdrawal = body(remote, signature + ' {', '\n}')
    code = change(code, '// WITHDRAW_STEP', signature.replace('-> Slot<R, W>', '->(out:Slot<R,W>)')
                  + '\n    ensures out==*old(result),*final(result)==Slot::<R,W>::Taken,\n'
                  + '{\n' + withdrawal + '\n}')
    check(executor, 'pub fn detach(mut self){ self.unregister(); }',
          'impl<T> Drop for Task<T>{fn drop(&mut self){self.abort(); self.unregister();}}')
    unregister = body(executor, 'fn unregister(&mut self) {', '\n    }')
    unregister = change(unregister, 'Some(parts) = self.parts.take()', 'Some(_) = parts.take()')
    unregister = change(unregister, '&mut parts.join.borrow_mut()', 'slot')
    unregister = change(unregister, 'let _ = isolated(|| drop(abandoned));', 'return Some(abandoned);')
    code = change(code, '// UNREGISTER_BODY', unregister + '\n    None')
    steps = ROOT / 'crates/verus-async/src/join.rs'
    code = change(code, '// RECEIPT_STEPS', f'#[path = "{steps}"] mod join;')
    code = change(code, '// CHECKED_OBSERVE', observe.strip())
    code = change(code, '// CHECKED_RELEASE', finish.strip())
    return '\nmod recycler {\n' + code + '}\n'


def project():
    check(QUEUE,
          '#[path="vacancy_map.rs"]mod vacancy_map;',
          'let result=change(&mut queue); self.waiting.store(queue.parked.len(),Ordering::Relaxed); result',
          'fn released(&self) {fence(Ordering::SeqCst); if self.waiting.load(Ordering::Relaxed)!=0'
          '{self.wake_oldest();}}',
          'fn offered(&self) {if self.waiting.load(Ordering::Relaxed)!=0 {self.wake_oldest();}}',
          'let(first,limit)=self.update(|queue|(queue.parked.pop_first(),queue.next));'
          'let Some((id,waker))=first else{return};'
          'if isolated(||waker.wake()).is_err(){self.retry_release(id,limit);}',
          'while failed<limit{let next=self.update(|queue|{'
          'let (&id,_)=queue.parked.range(failed+1..=limit).next()?;'
          'Some((id,queue.parked.remove(&id).unwrap()))});'
          'let Some((id,waker))=next else{return};'
          'if isolated(||waker.wake()).is_ok(){return;}failed=id;}',
          'for (_,waker) in self.update(|queue| vacancy_map::detach(&mut queue.parked))'
          '{let _=isolated(|| waker.wake());}',
          'let displaced=self.vacancy.update(|queue|{'
          'vacancy_map::register(&mut queue.parked,&mut queue.next,&mut self.id,waker)'
          '});fence(Ordering::SeqCst);let _=isolated(||drop(displaced));',
          'let Some(id)=self.id else{return};'
          'let(retired,forward)=self.vacancy.update(|queue|vacancy_map::remove(&mut queue.parked,id));'
          'if forward{self.vacancy.wake_oldest();}else{let _=isolated(||drop(retired));}')
    # The credit is visible before the fence that precedes both checks, and
    # a waiter drains it under the lock of its scan.
    check((RUNTIME / 'return_handshake.rs').read_text(),
          'macro_rules! publish_return {($op:ident,$state:tt)=>{{'
          '$op!($state,pending.fetch_add(1,Ordering::Release));',
          'if $op!($state,pending.load(Ordering::Acquire))!=0 {')
    check(SPAWN, 'let mut inbox=shard.lock().unwrap(); if inbox.refusing || inbox.closed {continue;}'
          'shard.returns.drain(&mut inbox.live);')

    check(SPAWN,
          'fn stop(&self) {for shard in self.spawner.shards.iter(){close(shard);}}',
          'self.stop(); if !self.threads.is_empty() {self.spawner.answer_waiters();}',
          'if thread.spawn(move || spawner.answer_waiters()).is_err() {self.answer_waiters();}',
          'fn answer_waiters(&self) {self.vacancy.closed(); for shard in self.shards.iter()'
          '{shard.pinned.closed();}}')
    # Every form with a limit answers as well, and only after it has closed.
    shutdown = re.sub(r'\s+', '', (RUNTIME / 'shutdown.rs').read_text())
    if shutdown.count('self.stop();') != 3 or shutdown.count('self.stop();self.spawner.answer_elsewhere();') != 3:
        raise ValueError('review who answers the waiters of a shutdown')
    admission = split(SPAWN, 'fn admit_wait<')[1]
    initial = body(admission.split('\n}', 1)[0], 'crate::coop::checkpoint().await;', 'let mut ticket = Ticket::new(vacancy.clone());')
    initial = change(initial, 'let first = future.take().expect("stored above");', '')
    initial = change(initial, 'future = match submit(first)', 'let mut future = match submit(future,initial)')
    initial = change(initial, 'return done', 'return Admission::Settled(done)')
    retry = body(admission.split('\n}', 1)[0], 'poll_fn(|cx| {', '\n        })')
    if not retry.strip().startswith('ticket.register(cx.waker().clone());'):
        raise ValueError('attempt without prior registration')
    retry = change(retry, 'ticket.register(cx.waker().clone());', '')
    retry = change(retry, 'submit(next)', 'submit(next,offers)')
    retry = change(retry, 'future = Some(', '*future = Some(')

    # Skip what locked_submit covers. A scan ends at the first admission.
    check(SPAWN, 'return Ok(join); } Err(SpawnError::new(kind,future))')
    init, step = split(body(body(SPAWN, '    fn submit<F, O: Observer>(', '\n    }'), "F::Output: Send + 'static,\n    {",
                            '\n        }\n        Err('), 'for id in targets {')
    closed, step = split(step, 'if inbox.refusing || inbox.closed {')
    check(closed, 'let shard=&self.shards[id]; let mut inbox=shard.lock().unwrap();')
    step = 'if outcome==Offer::Closed {' + step
    step = change(step, 'shard.returns.drain(&mut inbox.live);', '')
    step = change(step, 'inbox.live == self.capacity', 'outcome==Offer::Full')
    step, admit = split(step, 'let reservation = Reservation(Arc::downgrade(shard));')
    if not admit.rstrip().endswith('return Ok(join);'):
        raise ValueError('review the end of an admission')
    step += 'return Ok(future);'

    protocol = (ROOT / 'crates/verus-async/proofs/shared/vacancy.rs').read_text()
    minimum = (ROOT / 'crates/verus-async/proofs/shared/first_waiter.rs').read_text()
    # As for pop_first, the ordered range lookup is supplied by the map.
    failed = body(QUEUE, 'while failed < limit {', '\n        }')
    edit = body(failed, 'let next = self.update(|queue| {', '\n            });')
    edit = change(edit, 'let (&id, _) = queue.parked.range(failed + 1..=limit).next()?;',
                  'let Some(id)=key else {return (None,None)};')
    edit = change(edit, 'Some((id, queue.parked.remove(&id).unwrap()))',
                  'let waker=queue.parked.remove(&id).unwrap();')
    failed = edit + split(failed, 'let Some((id, waker)) = next else { return };')[1]
    failed = change(failed, 'isolated(|| waker.wake()).is_ok()', 'returned')
    failed = change(failed, 'return;', 'return (Some((id,waker)),None);')
    failed += '\n    (Some((id,waker)),Some(failed))'
    code = change(TEMPLATE, '#[path = "../src/runtime/vacancy_map.rs"] mod vacancy_map;', MAP_MODULE)
    code = change(code, '// FAILED_WAKE', failed)
    code = change(code, '// SHUTDOWN', protocol)
    code = change(code, '// CHECKED_MINIMUM', minimum)
    check(SPAWN,
          'shard.vacancy.released();shard.pinned.offered();',
          'drop((src,dst));local.vacancy.released();remote.pinned.offered();return Some(entry);',
          'admit_wait(&self.vacancy, future, |f| self.spawn_observed(f))',
          'let line=self.pinned(worker).unwrap_or(&self.vacancy); admit_wait(line, future, move |f| self.spawn_on(worker,f))',
          'let line=self.pinned(worker).unwrap_or(&self.vacancy); admit_wait(line, future, move |f| self.spawn_preferred(worker,f))')
    lines = 'shard.vacancy.released();shard.pinned.offered();'
    for name, action, out, queue, count, key, h in [
            ('vacancy', 'released', 'general', 'any', 'a', 'i', 'x'),
            ('pinned', 'offered', 'pinned', 'local', 'b', 'j', 'y')]:
        lines = change(lines, f'shard.{name}.{action}();',
                       f'let {out}=release_check({queue},{count},{key},Ghost({h}.updates),'
                       f'Ghost({h}.edits),Ghost(free),Ghost({h}.pair),Ghost({h}.tip));')
    code = change(code, '// RELEASE_LINES', lines)
    for key, text in [('ENTRY', initial), ('INIT', init), ('STEP', step), ('RETRY', retry),
                      ('FULL', body(ERROR, 'pub fn is_full(&self) -> bool {', '\n    }')),
                      ('INNER', body(ERROR, 'pub fn into_inner(self) -> F {', '\n    }'))]:
        code = change(code, '// ' + key, text)
    code = change(code, '// LIVE_PATH', '\n'.join([
        include(CRATE / 'proofs/returns.rs'),
        include(RUNTIME / 'return_handshake.rs'),
        include(ROOT / 'crates/verus-async/proofs/shared/receipt.rs'),
    ]))
    reply = (RUNTIME / 'reply.rs').read_text()
    check(reply, 'let waiter=disarm(&mut self.lock().unwrap().worker);',
          'Some(withdraw_pair(worker,result))',
          'if let Some(run)=worker_plan(&pair.worker,same){return run;}',
          'let (old,outcome)=resolve_pair(worker,result,value);drop(pair);drop(old);'
          'match outcome {Ok(Some(waiter))=>{let _=isolated(||waiter.signal());}'
          'Ok(None)=>{}Err(value)=>discard(value),}',
          'let Some((waiter,previous))=self.take_withdrawal() else{return;};'
          'if let Some(waker)=waiter {waker.wake();}discard(previous);')
    check(SPAWN, 'if !this.result.begin(cx) {return Poll::Ready(());}'
          'let future=this.payload.as_mut().as_pin_mut().unwrap();',
          'if this.as_mut().project().payload.is_some(){this.settle(Panics::default(),None);}')
    settle = body(SPAWN, 'fn settle(self: Pin<&mut Self>, mut panics: Panics, value: Option<F::Output>) {',
                  '\n    }')
    settle = change(settle, 'let this = self.project();', '')
    settle = change(settle, 'drop(freed);', '')
    settle = change(settle, 'let outcome = panics.outcome(value);', 'let outcome=Err::<(),u64>(job.2);')
    settle = change(settle, 'let clean = panics.keeps_result(destroy(this.payload));',
                    'let retired=payload.take().unwrap();')
    settle = change(settle, 'let freed = this.reservation.take().and_then(Reservation::free);',
                    'let credit=reservation.take().unwrap();'
                    'let (posted,asked)=pending.add(Ghost(prior_count));')
    settle = change(settle, 'let (result, rejected) = after_cleanup(outcome, Err(panics.reason()), clean);',
                    'let result=outcome;')
    settle = change(settle, 'this.result.resolve(result);',
                    'let (stale,signal)=resolve_pair(&mut worker,&mut slot,result);')
    settle = change(settle, 'discard(rejected);', '')
    settle = change(settle, 'discard(panics);', '')
    code = change(code, '// SETTLE_CANCELLED', settle)
    # The result is published between the two parts. It touches neither the credit nor a line.
    release = body(SPAWN, 'let shard = self.0.upgrade()?;', 'Some(Freed(shard))')
    release += body(SPAWN, 'let Self(shard) = self;', '\n    }')
    release = change(release, 'if shard.returns.publish() {',
                     'let (credit,asked)=live::post(armed); let mut owner=None; if asked {')
    release = change(release, 'let waiter = shard.lock().unwrap().waiter.take();',
                     'let waiter=waiter_slot.take();')
    release = change(release, 'waker.wake();', 'owner=Some(waker);')
    release = change(release, 'shard.vacancy.released();',
                     'let general=forward(any,any_head.is_some(),any_head);')
    release = change(release, 'shard.pinned.offered();',
                     'let pinned=forward(local,local_head.is_some(),local_head);')
    code = change(code, '// CREDIT_RELEASE', release)
    attempt = retry.replace('future', 'pending')
    attempt = change(attempt, 'match submit(next,offers)',
                     'let (answer,wake)=locked_submit(inbox,capacity,returned,movable,directory,next,join);'
                     'let outcome=match answer')
    code = change(code, '// LOCKED_RETRY', attempt + '; (outcome,wake)')
    code = change(code, '// LOCKED_DISPATCH', mutex_dispatch())
    return change(code, '// LOCKED_SUBMIT', mutex_offer()) + root_modules() + '\n' + fleet_bridge() + recycler_client()


def focused_control(source, scope):
    # Full positive verification checks every sibling. For negative
    # controls keep the same target code and all of its dependencies. A
    # register/recheck mutation does not need the entire worker proof.
    before, recycler = split(source, '\nmod recycler {\n')
    if scope == ['--verify-only-module', 'recycler']:
        return '#![allow(dead_code)]\nfn main() {}\nmod recycler {\n' + recycler
    if scope == ['--verify-root'] or scope in (['--verify-only-module', 'live'],
                                             ['--verify-only-module', 'vacancy_map'],
                                             ['--verify-only-module', 'vacancy_map::vacancy_ticket']):
        return split(before, '\nmod fleet {')[0]
    return before


def check_mutation(temp, verus, case):
    source, old, new, scope, target, args, expected, message = case
    # Keep the same crate name and isolate generated verifier artifacts.
    # Build the large mutated source only when a worker is available.
    with tempfile.TemporaryDirectory(dir=temp) as directory:
        path = Path(directory) / 'vacancy.rs'
        if old and source.count(old) != 1:
            raise ValueError(f'expected one mutation site in the full client for {target}')
        focused = focused_control(source, scope)
        path.write_text(change(focused, old, new) if old else focused)
        run = subprocess.run([verus, path, *scope, '--verify-function', target, *args],
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        if not run.returncode or expected not in run.stdout:
            raise RuntimeError(f'unexpected mutation result for {target}\n{run.stdout}')
    return message


if __name__ == '__main__':
    # The controls outlast every other root. By then the outer runner has idle processors.
    jobs = int(os.getenv('RITSU_VACANCY_JOBS') or min(4, os.cpu_count() or 1))
    if jobs < 1:
        raise ValueError('RITSU_VACANCY_JOBS must be positive')
    with tempfile.TemporaryDirectory(dir=ROOT / '.tools') as temp:
        path = Path(temp) / 'vacancy.rs'
        code = project()
        path.write_text(code)
        verus = os.getenv('VERUS', '.tools/verus-x86-linux/verus')
        subprocess.run([verus, path], check=True)
        linked = with_links(code)
        path.write_text(linked)
        physical = 'fleet::execution::physical'
        subprocess.run([verus, path, '--verify-module', physical], check=True)

        links = ['--verify-only-module', physical]
        terminal = ['--verify-only-module', physical + '::terminal']
        cases = [
            (with_links(code, wrong_serial=True), None, None, links, 'issue_link', [],
             'postcondition not satisfied', 'Rejected a different join identity for a linked packet'),
            (linked, 'empty.reclaim();', 'let _again=empty.clear(Ghost(value));', links, 'boxed_result', [],
             'precondition not satisfied', 'Rejected extracting a linked payload twice'),
        ]
        cases.append((linked, 'let (body,cleared)=retiring.clear(Ghost(value));',
                      'let (body,cleared)=retiring.clear(Ghost(replacement));',
                      links, 'boxed_abort_reuse', [], 'precondition not satisfied',
                      'Rejected assigning the replacement payload to the old allocation'))
        from mutate import mutate
        dispatch = CRATE / 'src/dispatch_steps.rs'
        for target, old, new in [
            ('reserve_index', 'Some(id) => id,', 'Some(_) => slots.len(),'),
            ('install_job', '*slot = Some(resident);', '*slot = None;'),
        ]:
            broken = mutate(dispatch.read_text(), old, new)
            changed = change(code, f'#[path = "{dispatch}"] mod dispatch_steps;',
                             'mod dispatch_steps {\n' + broken + '}')
            cases.append((changed, None, None, ['--verify-only-module', 'fleet::execution::dispatch_steps'],
                          target, [], 'postcondition not satisfied', f'Rejected dispatch mutation in {target}'))
        for target, old, new in [
            ('consume_reply', '!nested && exclusive,prior,current);', 'exclusive,prior,current);'),
            ('unregister', 'return Some(abandoned);', 'return None;'),
            ('release', 'if prior_unique {', 'if true {'),
            ('release', 'if current_unique {', 'if true {'),
            ('acquire', 'if exclusive { let inner=&mut signal;', 'if true { let inner=&mut signal;'),
        ]:
            cases.append((code, old, new, ['--verify-only-module', 'recycler'], target, [],
                          'postcondition not satisfied', f'Rejected recycler mutation of {old}'))
        handshake = RUNTIME / 'return_handshake.rs'
        handshake_code = change(code, include(handshake), handshake.read_text())
        cases.append((handshake_code, 'parked_full.swap(true, Ordering::AcqRel)',
                      'parked_full.swap(false, Ordering::AcqRel)',
                      ['--verify-only-module', 'live'], 'recheck', [],
                      'postcondition not satisfied', 'Rejected skipping a saturated worker gate'))
        for target, old, new in [
            ('repoll', 'assert(plan.is_none());arm(worker,wake)', 'assert(plan.is_none());(true,None)'),
            ('boxed_poll_history', 'pending,Ghost(prior),signal,Ghost(a.last()),',
             'pending,Ghost(prior),None,Ghost(a.last()),'),
            ('closed_links', '\n    disposal\n', '\n    (disposal.0,false,disposal.2)\n'),
            ('closed_links', '\n    disposal\n',
             '\n    let (mut retired,wake,last)=disposal;'
             'if retired.len()>0 {let v=retired.pop().unwrap();retired.push((!v.0,v.1,v.2));}'
             '(retired,wake,last)\n'),
            ('boxed_refill', '(body,asked,removed,result,slot,lane.live)',
             '(body,asked,removed,result,slot,cap)'),
            ('boxed_overlap', 'if requested && !busy {disarm(&mut worker)}',
             'if !requested && !busy {disarm(&mut worker)}'),
        ]:
            # Replaying a poll history with a missing or misdirected wake
            # takes more solver work than verifying the positive path.
            heavy = target in {'boxed_poll_history', 'boxed_overlap'}
            args = ['--rlimit', '25'] if heavy else []
            cases.append((linked, old, new, links, target, args, 'postcondition not satisfied',
                          f'Rejected linked worker registration mutation in {target}'))
        for target, old, new in [
            ('locate_tail', 'assert(order@[i as int]==0);\n    i',
             'assert(order@[i as int]==0);\n    0usize'),
            ('unstarted_result', '(serial,body,sink,removed,issued)',
             '(serial,body,sink,removed,None)'),
            ('replacement_receipt', '(owned,wake,retired,signal,unused,released)',
             '(owned,wake,signal,retired,unused,released)'),
            ('replacement', '(released,cancel,observer,unused,None,false)',
             '(released,cancel,None,unused,None,false)'),
            ('settle_refilled', 'let secondary=panics.later;', 'let secondary=None;'),
            ('recover', 'assert(failed);Err(Some(panic))', 'assert(failed);Err(None)'),
            ('detach_slot', 'observe(slot,Some(keep))', 'observe(slot,None)'),
            ('pending_cleanup', '(signal,marks,sink,who,retired)', '(None,marks,sink,who,retired)'),
            ('detached_lifetime', 'detach_delivery(value,wake,parent,relay,before,abort)',
             'detach_delivery(value,wake,parent,relay,before,false)'),
            ('deliver', '(wake,(removed,None),Destination::Worker,value)',
             '(wake,(removed,None),Destination::Handle,value)'),
        ]:
            cases.append((linked, old, new, terminal, target, [], 'postcondition not satisfied',
                          f'Rejected terminal ownership mutation in {target}'))
        for target, old, new in [
            ('failure_owners', 'poll_value.clear(Ghost(original))',
             'poll_value.clear(Ghost(destructor))'),
            ('close_to_receipt', 'unstarted_result(&mut tokens,at,destruction,',
             'unstarted_result(&mut tokens,if at>0 {at-1} else {at},destruction,'),
        ]:
            cases.append((linked, old, new, terminal, target, [], 'precondition not satisfied',
                          f'Rejected a swapped allocation receipt in {target}'))
        controls = [
            ('PollMarks{suspended:true,..m}', 'PollMarks{suspended:true,woken:false,..m}',
             'advance_poll', 'postcondition not satisfied'),
            ('locked_retry(inbox,cap,1,false,directory,pending,join)',
             'locked_retry(inbox,cap,0,false,directory,pending,join)',
             'forwarded_refill', 'assertion failed'),
            ('if edit==LaneEdit::Take(0)', 'if edit==LaneEdit::Keep',
             'rank_step', 'assertion failed'),
            ('let binding=id;', 'let binding=victim;', 'checked_steal', 'postcondition not satisfied'),
            ('Action::Release=>if w==owner {(0,1)}', 'Action::Release=>if w==j.home {(0,1)}',
             'counter_action', 'postcondition not satisfied'),
            ('(handover.unwrap().0,notify,cleared,asked,seen)',
             '(handover.unwrap().0,notify,cleared,asked,Some(src.live))',
             'steal_then_close', 'postcondition not satisfied'),
            ('(a,b,signal,other,next)', '(a,b,false,other,next)',
             'replay_turn', 'postcondition not satisfied'),
            ('slots[dst]=Some(PhysicalCount{live,pending:left});',
             'slots[dst]=Some(PhysicalCount{live:peer,pending:left});',
             'run_lanes', 'assertion failed'),
            ('inbox.idle=true;', 'inbox.idle=false;', 'dispatch_empty', 'postcondition not satisfied'),
            ('return Some(waker);', 'return None;', 'wake_owner', 'postcondition not satisfied'),
            ('return (Some(waker),true);', 'return (Some(waker),false);',
             'choose_waiter', 'postcondition not satisfied'),
            ('if!(served&&closed){return false;}', 'if served{return false;}',
             'callback_stop', 'postcondition not satisfied'),
            ('ready.root = true;', 'ready.root = false;', 'root_publish', 'postcondition not satisfied'),
            ('dispatch_steps::next_turn(false,tasks)', 'dispatch_steps::next_turn(ready.root,tasks)',
             'pending_step', 'assertion failed'),
            ('Some(job)=>job.0==tag.1', 'Some(job)=>true', 'take_due', 'postcondition not satisfied'),
            ('dispatch_steps::enqueue_task(tasks, id);', '',
             'signal_commit', 'postcondition not satisfied'),
            ('let _=signal_commit(state,tasks,signal.unwrap(),Event::Wake);\n    }\n    dispatch_steps::release_index',
             'let _lost=signal;\n    }\n    dispatch_steps::release_index',
             'interrupt_requeue', 'postcondition not satisfied'),
            ('dispatch_steps::release_index(slot,free,index);\n    *state=lifecycle::retire(*state);',
             '*state=lifecycle::retire(*state);',
             'claim_cleanup', 'postcondition not satisfied'),
            ('let stale=dispatch_steps::take_job(slot,same);',
             'let stale=dispatch_steps::take_job(slot,true);',
             'replace_after_release', 'assertion failed'),
            ('    chosen\n}', '    let _=control.take(); chosen\n}',
             'select_arrival', 'postcondition not satisfied'),
            ('let index=install_active(slots,free,tasks,item);',
             'let index=0usize;', 'nested_offers', 'assertion failed'),
            ('dispatch_steps::install_job(&mut slots[index],body);',
             'let other=if tag==0 {1u64} else {0u64}; dispatch_steps::install_job(&mut slots[index],(other,body.1));',
             'install_active', 'assertion failed'),
            ('(notify,signal,body,removed,result,slot,cleared,ask)',
             '(notify,None,body,removed,result,slot,cleared,ask)',
             'refill_cancel', 'postcondition not satisfied'),
            ('owner=Some(waker);', 'owner=None;', 'release_window', 'postcondition not satisfied'),
            ('posted.drain(&mut inbox.live,Ghost(1))', 'posted',
             'cancelled_turn', 'assertion failed'),
            ('(retired,wake,result,received.unwrap(),displaced,relay)',
             '(displaced,wake,result,received.unwrap(),retired,relay)',
             'pinned_turn', 'postcondition not satisfied'),
            ('(cleared,Some(inbox.live))', '(cleared,Some(0usize))',
             'read_outstanding', 'postcondition not satisfied'),
            ('ownership_split(original,queue_ids(w,batch.remove(at)),queue_ids(w,log.push(batch[at])))',
             'ownership_split(original,queue_ids(w,batch),queue_ids(w,log.push(batch[at])))',
             'return_identity', 'postcondition not satisfied'),
            ('proof {due=0usize;}', '', 'finish_closed', 'assertion failed'),
            ('(job,more,false)', '(job,false,false)', 'locked_dispatch', 'postcondition not satisfied'),
            ('*pending = Some(error.into_inner());', '', 'locked_retry', 'postcondition not satisfied'),
            ('inbox.queue.push((movable,job,join));', 'inbox.queue.push((!movable,job,join));',
             'locked_submit', 'postcondition not satisfied'),
            ('(selected.1,wake,advance)', '(selected.1,None,advance)',
             'reentrant_failure', 'postcondition not satisfied'),
            ('failed = id;', 'failed = limit;', 'retry_release', 'postcondition not satisfied'),
            ('(result,wake,signal)', '(result,wake,None)', 'locked_scan', 'postcondition not satisfied'),
            ('(log,selected)', '(log,None)', 'failed_cohort', 'postcondition not satisfied'),
            ('if error.is_full() => Some(error.into_inner())', 'if !error.is_full() => Some(error.into_inner())',
             'begin_wait', 'postcondition not satisfied'),
            ('(batch,deliver,dispose.unwrap(),done)', '(batch,dispose.unwrap(),deliver,done)',
             'close_member', 'postcondition not satisfied'),
            ('(displaced,delivered,batch,outcome)', '(delivered,displaced,batch,outcome)',
             'close_during_register', 'postcondition not satisfied'),
            ('(events,selected,retired.unwrap(),outcome)', '(events,retired.unwrap(),selected,outcome)',
             'settle_oldest', 'postcondition not satisfied'),
            ('let relay=forward(queue,due,head);', 'let relay=forward(queue,false,head);',
             'selected_during_register', 'postcondition not satisfied'),
            ('(observer,true)', '(observer,false)', 'refresh_oldest', 'postcondition not satisfied'),
            ('(general,pinned)', '(general,None)', 'paired_release', 'postcondition not satisfied'),
            ('std::mem::swap(parked, &mut cohort);', '', 'detach', 'postcondition not satisfied'),
            ('*ticket = Some(*next);', '*ticket = None;', 'assign', 'postcondition not satisfied'),
            ('None => (None, true),', 'None => (None, false),', 'remove', 'postcondition not satisfied'),
            ('*future = Some(error.into_inner());', '', 'retry', 'postcondition not satisfied'),
            ('return Ok(future);', 'continue;', 'submit', 'invariant not satisfied'),
            ('        return tip;', '        return start;', 'source_of_wait', 'postcondition not satisfied'),
            ('if observed!=0 {', 'if observed>1 {', 'release_check', 'postcondition not satisfied'),
            ('(batch,calls)', 'if calls.len()>0 {let _=calls.pop();}(batch,calls)',
             'consume_batch', 'postcondition not satisfied'),
            (None, None, 'no_double_miss', 'postcondition not satisfied'),
        ]
        # Only the negative controls need an editable copy of the module.
        ticket = (RUNTIME / 'vacancy_ticket.rs').read_text()
        source = change(MAP_PATH.read_text(), '#[path = "vacancy_ticket.rs"]\nmod vacancy_ticket;',
                        'mod vacancy_ticket {\n' + ticket + '}')
        map_control = change(code, MAP_MODULE, 'mod vacancy_map {\n' + source + '}')
        for old, new, target, expected in controls:
            source = code
            args = [] if old else ['--cfg', 'missing_register_fence_control']
            if target == 'assign':
                source = map_control
                scope = ['--verify-only-module', 'vacancy_map::vacancy_ticket']
            elif target in {'remove', 'detach'}:
                source = map_control
                scope = ['--verify-only-module', 'vacancy_map']
            elif target in {'checked_steal', 'rank_step', 'finish_closed', 'read_outstanding',
                           'advance_poll', 'refill_cancel', 'counter_action', 'steal_then_close',
                           'replay_turn', 'run_lanes', 'dispatch_empty', 'wake_owner', 'choose_waiter',
                           'root_publish', 'pending_step', 'take_due', 'signal_commit', 'interrupt_requeue', 'claim_cleanup', 'replace_after_release', 'nested_offers', 'install_active', 'select_arrival', 'callback_stop', 'return_identity'}:
                scope = ['--verify-only-module', 'fleet::execution']
            else:
                scope = ['--verify-root']
            cases.append((source, old, new, scope, target, args, expected,
                          f'Rejected vacancy mutation in {target}'))

        # Report in source order regardless of verifier completion order.
        with ThreadPoolExecutor(max_workers=jobs) as pool:
            for message in pool.map(lambda case: check_mutation(temp, verus, case), cases):
                print(message)
