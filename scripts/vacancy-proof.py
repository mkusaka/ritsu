#!/usr/bin/env python3
"""Check admission wait edits, fence placement and payload transfer."""
import os
import re
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CRATE = ROOT / 'crates/ritsu'
RUNTIME = CRATE / 'src/runtime'
QUEUE = (RUNTIME / 'vacancy.rs').read_text()
ERROR = (RUNTIME / 'spawn_error.rs').read_text()
SPAWN = RUNTIME.with_suffix('.rs').read_text()
TEMPLATE = (CRATE / 'proofs/vacancy.rs').read_text()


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
    check(construct, 'payload: Some(future), reservation: Some(reservation),',
          'Inline::new(future,reservation);', 'let (job, join) = separate(future,reservation);')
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


def mutex_dispatch():
    code = body(SPAWN, '\nfn dispatch(', '\n}')
    code = body(code, 'let mut inbox = owner.0.lock().unwrap();', 'drop(inbox);')
    code = change(code, 'return Dispatch::Stop;', 'return (None,false,true);')
    code = change(code, 'inbox.waiter.get_or_insert_with(|| waiter.clone());',
                  'if inbox.waiter.is_none() {inbox.waiter=Some(waiter);}')
    code = change(code, 'return Dispatch::Wait;', 'return (None,false,false);')
    code = change(code, 'inbox.queue.pop_front()', 'Some(inbox.queue.remove(0))')
    code = change(code, '!inbox.queue.is_empty()', 'inbox.queue.len()>0')
    code = change(code, 'let mut scan = false;', '')
    code = change(code, 'if let Some(pool) = pool {', 'if directory {')
    code = change(code, 'let dir = pool.directory.as_ref().unwrap();', '')
    code = change(code, 'job.as_ref().is_some_and(|e| e.movable)', 'job.as_ref().unwrap().0')
    code = change(code, 'dir.work.clear(id);', 'inbox.work=false;')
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


def fleet_bridge():
    proofs = ROOT / 'crates/verus-async/proofs'
    fleet = (proofs / 'fleet.rs').read_text()
    fleet = change(fleet, 'include!("stealing.rs");', f'include!("{proofs}/stealing.rs");')
    client = (CRATE / 'proofs/support/locked_fleet.rs').read_text()
    client = change(client, '// STEAL_ENTRY', steal_entry())
    stop = body(SPAWN, '\nfn close(shard: &Shard) {', '\n}')
    stop = body(stop, 'let mut inbox = shard.lock().unwrap();', '\n    };')
    client = change(client, '// STOP_ENTRY', stop)
    owner = body(SPAWN, 'impl Drop for Owner {', '\n}')
    check(owner, 'close(&self.0); self.0.vacancy.closed(); self.0.pinned.closed();',
          'let discarded=std::mem::take(&mut self.0.lock().unwrap().queue);drop(discarded);')
    detached = body(owner, 'let discarded = ', 'drop(discarded);')
    detached = change(detached, 'std::mem::take(&mut self.0.lock().unwrap().queue);',
                      'let mut discarded=Vec::new(); std::mem::swap(&mut inbox.queue,&mut discarded);')
    client = change(client, '// DETACH_ENTRY', detached)
    fleet = change(fleet, 'include!("remote.rs");', f'include!("{proofs}/remote.rs");\n' + client)
    return '\nmod fleet {\n' + fleet + '\n}\n'


def with_links(code, wrong_serial=False):
    links = ROOT / 'crates/verus-memory/proofs/links.rs'
    client = (CRATE / 'proofs/support/linked_fleet.rs').read_text()
    allocation = ROOT / 'crates/verus-memory/proofs/support/raw_box.rs'
    client = change(client, '// RAW_BOX_CLIENT', f'include!("{allocation}");')
    receipt = ROOT / 'crates/verus-async/proofs/shared/receipt.rs'
    client = change(client, '// RECEIPT_CLIENT', f'include!("{receipt}");')
    if wrong_serial:
        client = change(client, 'let serial=packet.2;', 'let serial=if packet.2==0 {1u64} else {0u64};')
    return change(code, 'mod execution {',
                  f'mod execution {{\nmod physical {{include!("{links}");\n{client}\n}}')


def project():
    check(QUEUE,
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
          'for (_,waker) in self.update(|queue| std::mem::take(&mut queue.parked))'
          '{let _=isolated(|| waker.wake());}',
          'queue.parked.insert(id,waker) }); fence(Ordering::SeqCst);')
    check((RUNTIME / 'seat.rs').read_text(),
          'self.lanes[lane].free.fetch_or(bit,LEASE_RELEASE);debug_assert_eq!(old & bit,0);'
          'released(&self.lanes);')
    check((RUNTIME / 'lease_steps.rs').read_text(), '$emit!(Relaxed,Acquire,Relaxed,Release);')
    check((RUNTIME / 'atomic_pool.rs').read_text(), 'fn released(lanes:&Lanes){lanes.vacancy.released();lanes.pinned.offered();}')

    # Expand Option::get_or_insert_with, preserving its lazy branch.
    reg = body(QUEUE, 'let displaced = self.vacancy.update(|queue| {', '\n        });')
    init = body(reg, 'let id = *self.id.get_or_insert_with(|| {', '});')
    reg = change(reg, 'let id = *self.id.get_or_insert_with(|| {' + init + '});',
                 'let id=match *ticket {Some(id)=>id,None=>{let new={' + init +
                 '}; *ticket=Some(new); new}};')
    cancel = body(QUEUE, 'fn drop(&mut self) {', '\n    }')
    cancel = change(cancel, 'self.id else { return }', 'ticket else { return (None,false) }')
    cancel = change(cancel, 'self.vacancy.update(|queue| queue.parked.remove(&id))',
                    'queue.parked.remove(&id)')
    cancel = change(cancel, 'let _ = isolated(|| drop(waker));', '(Some(waker),false)')
    cancel = change(cancel, 'self.vacancy.wake_oldest()', '(None,true)')

    check(SPAWN,
          'for inbox in pool.iter(){inbox.close();}} for shard in self.spawner.shards.iter()'
          '{close(shard);} self.spawner.answer_waiters();',
          'fn answer_waiters(&self) {self.vacancy.closed(); for id in 0..self.worker_count()'
          '{self.pinned(id).expect("worker index").closed();}}')
    admission = split(SPAWN, 'async fn admit_wait<')[1]
    initial = body(admission.split('\n}', 1)[0], 'crate::coop::checkpoint().await;', 'let mut ticket = Ticket::new(vacancy.clone());')
    initial = change(initial, 'submit(future)', 'submit(future,initial)')
    initial = change(initial, 'return done', 'return Admission::Settled(done)')
    retry = body(admission.split('\n}', 1)[0], 'poll_fn(|cx| {', '\n    })')
    if not retry.strip().startswith('ticket.register(cx.waker().clone());'):
        raise ValueError('attempt without prior registration')
    retry = change(retry, 'ticket.register(cx.waker().clone());', '')
    retry = change(retry, 'submit(next)', 'submit(next,offers)')
    retry = change(retry, 'future = Some(', '*future = Some(')

    pool = (RUNTIME / 'atomic_pool.rs').read_text()
    check(pool, 'return Ok(join); } Err(SpawnError::new(kind, future))')
    check((RUNTIME / 'reply/inline.rs').read_text(),
          'let credit = self.reservation.take(); let mut future = None::<F>;'
          'self.runner.reclaim(&mut future); drop(credit); future.expect("unstarted future")')
    init, step = split(body(pool, "F::Output: Send + 'static,\n{", '// Only a scheduling hint.'),
                       'for target in targets {')
    step = change(step, 'let inbox = &pool[target];', '')
    step = change(step, 'inbox.refusing()', 'outcome==Offer::Closed')
    step = change(step, 'let Some(lease) = inbox.claim() else {', 'if outcome==Offer::Full {')
    step = change(step, 'let position = lease.position;', '')
    step = change(step, 'let (task, join) = Inline::atomic(future, lease, inbox.wake_limit);', '')
    step = change(step, 'if let Err(rejected) = inbox.publish(position, task, movable) {',
                  'match publish(future,outcome) { Ok(owned)=>return Ok(owned), Err(rejected)=>{')
    step = change(step, 'rejected.reclaim()', 'rejected') + '}'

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
    code = change(TEMPLATE, '// FAILED_WAKE', failed)
    code = change(code, '// SHUTDOWN', protocol)
    code = change(code, '// CHECKED_MINIMUM', minimum)
    check(SPAWN,
          'shard.vacancy.released();shard.pinned.offered();',
          'drop((src,dst));local.vacancy.released();remote.pinned.offered();return Some(entry);',
          'admit_wait(&self.vacancy, future, |f| self.spawn_observed(f)).await',
          'Some(line) => admit_wait(line, future, |f| self.spawn_on(worker,f)).await',
          'Some(line) => admit_wait(line, future, |f| self.spawn_preferred(worker,f)).await')
    lines = body(pool, 'fn released(lanes: &Lanes) {', '\n}')
    for name, action, out, queue, count, key, h in [
            ('vacancy', 'released', 'general', 'any', 'a', 'i', 'x'),
            ('pinned', 'offered', 'pinned', 'local', 'b', 'j', 'y')]:
        lines = change(lines, f'lanes.{name}.{action}();',
                       f'let {out}=release_check({queue},{count},{key},Ghost({h}.updates),'
                       f'Ghost({h}.edits),Ghost(masks),Ghost({h}.pair),Ghost({h}.tip));')
    code = change(code, '// RELEASE_LINES', lines)
    for key, text in [('ENTRY', initial), ('INIT', init), ('STEP', step), ('REGISTER', reg), ('CANCEL', cancel), ('RETRY', retry),
                      ('FULL', body(ERROR, 'pub fn is_full(&self) -> bool {', '\n    }')),
                      ('INNER', body(ERROR, 'pub fn into_inner(self) -> F {', '\n    }'))]:
        code = change(code, '// ' + key, text)
    code = change(code, '// LIVE_PATH', f'include!("{CRATE}/proofs/returns.rs");\n'
                  f'include!("{RUNTIME}/return_handshake.rs");\n'
                  f'include!("{ROOT}/crates/verus-async/proofs/shared/receipt.rs");')
    reply = (RUNTIME / 'reply.rs').read_text()
    check(reply, 'let waiter=disarm(&mut self.lock().unwrap().worker);',
          'Some(withdraw_pair(worker,result))',
          'if let Some(run)=worker_plan(&pair.worker,same){return run;}',
          'let (old,outcome)=resolve_pair(worker,result,value);drop(pair);drop(old);')
    check(SPAWN, 'if !this.result.begin(cx) {return Poll::Ready(());}'
          'let future=this.payload.as_mut().as_pin_mut().unwrap();',
          'if this.as_mut().project().payload.is_some(){this.settle(Panics::default(),None);}')
    settle = body(SPAWN, 'fn settle(self: Pin<&mut Self>, mut panics: Panics, value: Option<F::Output>) {',
                  '\n    }')
    settle = change(settle, 'let this = self.project();', '')
    settle = change(settle, 'let outcome = panics.outcome(value);', 'let outcome=Err::<(),u64>(job.2);')
    settle = change(settle, 'let clean = panics.keeps_result(destroy(this.payload));',
                    'let retired=payload.take().unwrap();')
    settle = change(settle, 'drop(this.reservation.take());', 'let credit=reservation.take().unwrap();')
    settle = change(settle, 'let (result, rejected) = after_cleanup(outcome, Err(panics.reason()), clean);',
                    'let result=outcome;')
    settle = change(settle, 'this.result.resolve(result);',
                    'let (stale,signal)=resolve_pair(&mut worker,&mut slot,result);')
    settle = change(settle, 'discard(rejected);', '')
    settle = change(settle, 'discard(panics);', '')
    code = change(code, '// SETTLE_CANCELLED', settle)
    release = body(SPAWN, 'impl Drop for Reservation {', '\n}')
    release = body(release, 'if let Some(shard) = self.0.upgrade() {', '\n        }')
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
    return change(code, '// LOCKED_SUBMIT', mutex_offer()) + fleet_bridge()


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(dir=ROOT / '.tools') as temp:
        path = Path(temp) / 'vacancy.rs'
        code = project()
        path.write_text(code)
        verus = os.getenv('VERUS', '.tools/verus-x86-linux/verus')
        subprocess.run([verus, path], check=True)
        path.write_text(with_links(code))
        physical = 'fleet::execution::physical'
        subprocess.run([verus, path, '--verify-module', physical], check=True)
        path.write_text(with_links(code, wrong_serial=True))
        run = subprocess.run([verus, path, '--verify-only-module', physical, '--verify-function', 'issue_link'],
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        if not run.returncode or 'postcondition not satisfied' not in run.stdout:
            raise RuntimeError(f'unexpected mutation result for issue_link\n{run.stdout}')
        print('Rejected a different join identity for a linked packet')
        twice = change(with_links(code), 'empty.reclaim();', 'let _again=empty.clear(Ghost(value));')
        path.write_text(twice)
        run = subprocess.run([verus, path, '--verify-only-module', physical, '--verify-function', 'boxed_result'],
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        if not run.returncode or 'precondition not satisfied' not in run.stdout:
            raise RuntimeError(f'unexpected second-clear mutation result\n{run.stdout}')
        print('Rejected extracting a linked payload twice')
        controls = [
            ('if edit==LaneEdit::Take(0)', 'if edit==LaneEdit::Keep',
             'rank_step', 'assertion failed'),
            ('let binding=id;', 'let binding=victim;', 'checked_steal', 'postcondition not satisfied'),
            ('owner=Some(waker);', 'owner=None;', 'release_window', 'postcondition not satisfied'),
            ('posted.drain(&mut inbox.live);', '',
             'cancelled_turn', 'postcondition not satisfied'),
            ('(retired,wake,result,received.unwrap(),displaced,relay)',
             '(displaced,wake,result,received.unwrap(),retired,relay)',
             'pinned_turn', 'postcondition not satisfied'),
            ('(job,more,false)', '(job,false,false)', 'locked_dispatch', 'postcondition not satisfied'),
            ('*pending = Some(error.into_inner());', '', 'locked_retry', 'postcondition not satisfied'),
            ('inbox.queue.push((movable,job,join));', 'inbox.queue.push((!movable,job,join));',
             'locked_submit', 'postcondition not satisfied'),
            ('(selected.1,wake,advance)', '(selected.1,None,advance)',
             'reentrant_failure', 'postcondition not satisfied'),
            ('failed = id;', 'failed = limit;', 'retry_release', 'postcondition not satisfied'),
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
            ('None => (None,true)', 'None => (None,false)', 'cancel', 'postcondition not satisfied'),
            ('*future = Some(error.into_inner());', '', 'retry', 'postcondition not satisfied'),
            ('future = rejected;', 'return Err(SpawnError{kind,future:rejected});',
             'submit', 'postcondition not satisfied'),
            ('if observed!=0 {', 'if observed>1 {', 'release_check', 'postcondition not satisfied'),
            (None, None, 'no_double_miss', 'postcondition not satisfied'),
        ]
        for old, new, target, expected in controls:
            args = [] if old else ['--cfg', 'missing_register_fence_control']
            path.write_text(change(code, old, new) if old else code)
            if target in {'checked_steal', 'rank_step'}:
                scope = ['--verify-only-module', 'fleet::execution']
            else:
                scope = ['--verify-root']
            run = subprocess.run([verus, path, *scope, '--verify-function', target, *args],
                                 stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            if not run.returncode or expected not in run.stdout:
                raise RuntimeError(f'unexpected mutation result for {target}\n{run.stdout}')
            print(f'Rejected vacancy mutation in {target}')
