//! Executable witness for one logical generation. The included harnesses
//! verify the production decision bodies at their ordinary Rust signatures.
#![allow(dead_code)]
mod task {
    include!("../../verus-async/proofs/executable.rs");
}
mod channel {
    include!("../../verus-memory/proofs/publication.rs");
    verus! {
        pub struct Cell<T> { inner: Slot<T> }
        impl<T> Cell<T> {
            pub closed spec fn empty(self) -> bool { self.inner == Slot::<T>::Empty }
            pub closed spec fn contains(self, x: Option<T>) -> bool {
                match x {
                    None => self.inner == Slot::<T>::Closed,
                    Some(v) => self.inner == Slot::Full(v),
                }
            }
            pub fn new() -> (c: Self)
                ensures c.empty(),
            { Cell { inner: Slot::Empty } }

            pub fn register_check(&mut self) -> (pending: bool)
                requires old(self).empty(),
                ensures pending, final(self).empty(),
            {
                matches!(take(&mut self.inner), Err(TryTakeError::Empty))
            }

            pub fn resolve(&mut self, x: Option<T>)
                requires old(self).empty(),
                ensures final(self).contains(x),
            {
                match x {
                    Some(v) => { let _ = publish(&mut self.inner, v); }
                    None => { let _ = close(&mut self.inner); }
                }
            }

            pub fn consume(&mut self, Ghost(x): Ghost<Option<T>>) -> (out: Option<T>)
                requires old(self).contains(x),
                ensures out == x, final(self).contains(None),
            {
                match take(&mut self.inner) {
                    Ok(v) => Some(v),
                    Err(_) => None,
                }
            }
        }
    }
}

mod parent {
    include!("../../verus-async/proofs/remote.rs");
    verus! {
        // Resolve, model the sender's destructor, and observe through the latest waker.
        pub fn join<T>(value: Result<Option<T>, ()>) -> (out: Result<Option<T>, ()>)
            ensures out == value,
        {
            let mut slot = Slot::Waiting(Some(1u8));
            let _ = observe(&mut slot, Some(2u8));
            let woken = finish(&mut slot, value);
            assert(woken == Ok(Some(2u8)));
            let ignored = finish(&mut slot, Err(()));
            assert(ignored == Err(Err(())));
            let (result, _) = observe(&mut slot, None);
            assert(slot == Slot::<Result<Option<T>, ()>, u8>::Taken);
            match result {
                Slot::Finished(v) => v,
                _ => { assert(false); Err(()) }
            }
        }
    }
}

use vstd::prelude::*;
use task::{apply, retire, State, Event, Effect};
include!("../../verus-async/src/waiter.rs");
include!("../src/turn.rs");
macro_rules! checks {
    (pub fn register<W>($c:ident: &mut Option<W>, $w:ident: W) -> Option<W> $reg:block
     pub fn claim<W>($s:ident: &mut Option<W>) -> Option<W> $take:block) => {
        verus! {
            fn register<W>($c:&mut Option<W>, $w:W) -> (out: Option<W>)
                ensures out == *old($c), *final($c) == Some($w),
            $reg
            fn claim<W>($s:&mut Option<W>) -> (out: Option<W>)
                ensures out == *old($s), *final($s) == None::<W>,
            $take
        }
    };
    ($t:item fn choose($r:ident: bool, $q:ident: bool) -> Turn $body:block) => {
        verus! {
            $t
            fn choose($r: bool, $q: bool) -> (out: Turn)
                ensures (out == Turn::Task) <==> (!$r && $q),
                    (out == Turn::Root) <==> $r,
            $body
        }
    }
}
waiter_transitions!(checks);
define_turn!(checks);
use std::collections::VecDeque;
include!("../src/dispatch_steps.rs");
macro_rules! check_dispatch {
    (fn enqueue_task<T>($tasks:ident: &mut VecDeque<T>, $signal:ident: T) $push:block
     fn next_turn<T>($root:ident: bool, $q:ident: &mut VecDeque<T>) -> (Turn, Option<T>) $pop:block
     fn take_job<T>($slot:ident: &mut Option<T>, $same:ident: bool) -> Option<T> $take:block
     fn finish_pending<T>($at:ident: &mut Option<T>, $job:ident: T, $effect:ident: Effect) -> Option<T> $finish:block
     fn release_index<T>($cell:ident: &Option<T>, $free:ident: &mut Vec<usize>, $id:ident: usize) $release:block) => {
        verus! {
            fn enqueue_task<T>($tasks: &mut VecDeque<T>, $signal: T)
                ensures final($tasks)@ == old($tasks)@.push($signal),
            $push

            fn next_turn<T>($root: bool, $q: &mut VecDeque<T>) -> (out: (Turn, Option<T>))
                ensures
                    (out.0 == Turn::Root) <==> $root,
                    (out.0 == Turn::Task) <==> (!$root && old($q)@.len() > 0),
                    out.0 == Turn::Task ==> out.1 == Some(old($q)@[0])
                        && final($q)@ == old($q)@.subrange(1, old($q)@.len() as int),
                    out.0 != Turn::Task ==> out.1 == None::<T> && final($q)@ == old($q)@,
            $pop

            fn take_job<T>($slot: &mut Option<T>, $same: bool) -> (out: Option<T>)
                ensures
                    $same ==> out == *old($slot) && *final($slot) == None::<T>,
                    !$same ==> out == None::<T> && *final($slot) == *old($slot),
            $take

            fn finish_pending<T>($at: &mut Option<T>, $job: T, $effect: Effect) -> (out: Option<T>)
                requires *old($at) == None::<T>,
                ensures
                    $effect == Effect::Drop ==> out == Some($job) && *final($at) == None::<T>,
                    $effect != Effect::Drop ==> out == None::<T> && *final($at) == Some($job),
            $finish

            fn release_index<T>($cell: &Option<T>, $free: &mut Vec<usize>, $id: usize)
                ensures
                    *$cell == None::<T> ==> final($free)@ == old($free)@.push($id),
                    *$cell != None::<T> ==> final($free)@ == old($free)@,
            $release
        }
    }
}
dispatch_steps!(check_dispatch);


verus! {
// Project one live signal to index 0. Queue elements stand for Arc identities,
// and the slot token stands for the owner-only Job. The identity predicate
// supplied by dispatch is the result of Arc::ptr_eq in the runtime.
fn lease(state: State, q: &mut VecDeque<usize>, slot: &mut Option<usize>)
    -> (out: (State, usize))
    requires
        state == State::Queued || state == State::Terminal,
        old(q)@ == seq![0usize],
        *old(slot) == Some(0usize),
    ensures
        final(q)@.len() == 0,
        *final(slot) == None::<usize>,
        out.1 == 0,
        state == State::Queued ==> out.0 == State::Running,
        state == State::Terminal ==> out.0 == State::Terminal,
{
    let (turn, signal) = next_turn(false, q);
    assert(turn == Turn::Task);
    let id = signal.unwrap();
    let same = *slot == Some(id);
    let job = take_job(slot, same).unwrap();
    let (next, effect, extra) = apply(state, Event::Begin);
    assert((effect == Effect::Poll) == (state == State::Queued) && !extra);
    (next, job)
}

fn return_pending(state: State, job: usize, q: &mut VecDeque<usize>,
                  slot: &mut Option<usize>, free: &mut Vec<usize>) -> (out: State)
    requires
        state == State::Running || state == State::Notified || state == State::Cancelling,
        job == 0, old(q)@.len() == 0, *old(slot) == None::<usize>, old(free)@.len() == 0,
    ensures
        state == State::Running ==> out == State::Idle,
        state == State::Notified ==> out == State::Queued,
        state == State::Cancelling ==> out == State::Terminal,
        out == State::Queued ==> final(q)@ == seq![0usize],
        out != State::Queued ==> final(q)@.len() == 0,
        out == State::Terminal ==> final(free)@ == seq![0usize] && *final(slot) == None::<usize>,
        out != State::Terminal ==> final(free)@.len() == 0 && *final(slot) == Some(job),
{
    let (next, effect, publish) = apply(state, Event::Pending);
    if publish {
        enqueue_task(q, job);
        assert(q@ =~= seq![0usize]);
    }
    let discarded = finish_pending(slot, job, effect);
    assert((discarded == Some(job)) == (state == State::Cancelling));
    release_index(&*slot, free, job);
    if matches!(state, State::Cancelling) {
        assert(free@ =~= seq![0usize]);
    }
    next
}

fn deliver(waiter: &mut Option<u8>, state: State) -> (out:(State,bool))
    requires *old(waiter) == Some(2u8), state == State::Idle || state == State::Running,
    ensures
        *final(waiter) == None::<u8>,
        state == State::Idle ==> out == (State::Queued, true),
        state == State::Running ==> out == (State::Notified, false),
{
    let claimed = claim(waiter);
    assert(claimed == Some(2u8));
    let (next, _, enqueue) = apply(state, Event::Wake);
    (next, enqueue)
}

enum Timing { Early, Registered, InPoll, Parked }

// One source resolution. None means that the sole sender was dropped.
// The parent receives exactly the child's result, even if the payload is non-Copy.
fn path<T>(value: Option<T>, timing: Timing, cancel_in_flight: bool)
    -> (out: Result<Option<T>,()>)
    ensures out == Ok(value),
{
    let ghost expected = value;
    let mut slot = channel::Cell::new();
    let mut waiter: Option<u8> = None;
    let mut queue = VecDeque::new();
    let mut resident = Some(0usize);
    let mut free = Vec::new();
    enqueue_task(&mut queue, 0usize);
    let (root, skipped) = next_turn(true, &mut queue);
    assert(root == Turn::Root && skipped == None::<usize>);
    assert(queue@ =~= seq![0usize]);
    let (mut state, mut job) = lease(State::Queued, &mut queue, &mut resident);
    match timing {
        Timing::Early => {
            slot.resolve(value);
            let absent = claim(&mut waiter);
            assert(absent == None::<u8>);
            let _ = register(&mut waiter, 2);
        },
        Timing::Registered => {
            let _ = register(&mut waiter, 2);
            slot.resolve(value);
            let (s, _) = deliver(&mut waiter, state);
            state = s;
        },
        Timing::InPoll | Timing::Parked => {
            let _ = register(&mut waiter, 2);
            let pending = slot.register_check();
            assert(pending);
            let queued = match timing {
                Timing::InPoll => {
                    slot.resolve(value);
                    let (s, _) = deliver(&mut waiter, state);
                    return_pending(s, job, &mut queue, &mut resident, &mut free)
                },
                _ => {
                    let idle = return_pending(state, job, &mut queue, &mut resident, &mut free);
                    slot.resolve(value);
                    let (s, publish) = deliver(&mut waiter, idle);
                    if publish {
                        enqueue_task(&mut queue, 0usize);
                    }
                    assert(queue@ =~= seq![0usize]);
                    s
                },
            };
            let (coalesced, _, duplicate) = apply(queued, Event::Wake);
            assert(!duplicate);
            let (running, resumed) = lease(coalesced, &mut queue, &mut resident);
            state = running;
            job = resumed;
            let _ = register(&mut waiter, 2);
        },
    }
    if cancel_in_flight {
        let (s, _, extra) = apply(state, Event::Cancel);
        assert(s == State::Cancelling && !extra);
        state = s;
    }
    let result = slot.consume(Ghost(expected));
    let _ = claim(&mut waiter);
    let joined = parent::join(Ok(result));
    let (done, effect, extra) = apply(state, Event::Ready);
    assert(done == State::Terminal && !extra && effect == Effect::Complete);
    release_index(&resident, &mut free, job);
    assert(free@ =~= seq![0usize]);
    assert(queue@.len() == 0 && resident == None::<usize>);
    let terminal = retire(done);
    let (stale, _, duplicate) = apply(terminal, Event::Wake);
    assert(stale == State::Terminal && !duplicate);
    joined
}

enum Stop { BeforePoll, Pending, DuringPoll, Shutdown, Panic }

fn withdrawal<T>(stop: Stop) -> (out:Result<Option<T>,()>)
    ensures out == Err(()),
{
    let mut waiter: Option<u8> = None;
    let mut queue = VecDeque::new();
    let mut resident = Some(0usize);
    let mut free = Vec::new();
    enqueue_task(&mut queue, 0usize);
    assert(queue@ =~= seq![0usize]);
    let mut state = State::Queued;
    if matches!(stop, Stop::BeforePoll) {
        let (s, _, extra) = apply(state, Event::Cancel);
        assert(!extra);
        state = s;
    }
    let (running, job) = lease(state, &mut queue, &mut resident);
    let done = match stop {
        Stop::BeforePoll | Stop::Panic => {
            release_index(&resident, &mut free, job);
            running
        },
        Stop::DuringPoll => {
            let _ = register(&mut waiter, 2);
            let (s, _, _) = apply(running, Event::Cancel);
            return_pending(s, job, &mut queue, &mut resident, &mut free)
        },
        _ => {
            let _ = register(&mut waiter, 2);
            let idle = return_pending(running, job, &mut queue, &mut resident, &mut free);
            if matches!(stop, Stop::Shutdown) {
                // Whole registry destruction does not recycle any index.
                idle
            } else {
                let (s, _, extra) = apply(idle, Event::Cancel);
                assert(extra);
                enqueue_task(&mut queue, 0usize);
                assert(queue@ =~= seq![0usize]);
                let (terminal, removed) = lease(s, &mut queue, &mut resident);
                release_index(&resident, &mut free, removed);
                terminal
            }
        },
    };
    assert(queue@.len() == 0);
    if matches!(stop, Stop::Shutdown) {
        assert(resident == Some(0usize) && free@.len() == 0);
    } else {
        assert(resident == None::<usize>);
        assert(free@ =~= seq![0usize]);
    }
    let terminal = retire(done);
    let _ = claim(&mut waiter);
    let (stale, effect, extra) = apply(terminal, Event::Wake);
    assert(stale == State::Terminal && !extra && effect == Effect::None);
    parent::join(Err(()))
}
}
mod fifo {
    include!("ticket_handoff.rs");
    verus! {
        pub fn roundtrip(id: u8) -> (out: u8)
            ensures out == id,
        {
            let empty = [0u8; 8];
            let full = append(empty, id);
            let closed_queue = seal(full);
            assert(contents(empty).len() == 0);
            assert(contents(closed_queue)[0] == id);
            assert(len(closed_queue) == 1);
            assert(closed_queue@[0] == closed_queue[0]);
            let drained = remove(closed_queue);
            assert(closed(drained) && len(drained) == 0);
            assert(contents(closed_queue)[0] == closed_queue[0]);
            closed_queue[0]
        }
    }
}
mod credits {
    include!("permits.rs");
    verus! {
        pub fn pass(cancel_first: bool) -> (free: usize)
            ensures free == 1,
        {
            // The parent owns the sole permit. The child waits behind an
            // optional predecessor that abandons its selected grant.
            let (f, r, o) = give_back(1, 0, 0, 1, false, true);
            let (f, r, o) = if cancel_first {
                give_back(1, f, r, o, true, true)
            } else { (f, r, o) };
            let (f, r, o) = observe(1, f, r, o, true);
            let (f, _, _) = give_back(1, f, r, o, false, false);
            f
        }
    }
}

verus! {
// TicketExecutor::try_spawn_result resolves a one-shot on success and
// closes it on withdrawal. Retirement may race a previously claimed wake.
fn ticket_delivery<T>(value: Option<T>, id: usize, peers: [u8; 8], schedule: u8)
    -> (out: Option<T>)
    requires fifo::valid_peers(peers, id), schedule <= 2,
    ensures out == value,
{
    let ghost expected = value;
    let mut response = channel::Cell::new();
    let pending = response.register_check();
    assert(pending);
    let mut free = Vec::new();
    free.push(id);
    let dispatched = fifo::start_ticket(&mut free, peers);
    assert(dispatched == id && free@.len() == 0);
    let mut live = 1usize;
    let closed = match value {
        Some(v) => { response.resolve(Some(v)); false },
        None => true,
    };
    let retired = fifo::finish_ticket(dispatched, schedule, &mut live, &mut free);
    assert(live == 0 && free@ =~= seq![id]);
    // On cancellation, observe channel close only after owner cleanup.
    if closed { response.resolve(None); }
    let replacement = fifo::reuse_ticket(&mut free, retired);
    assert(replacement == id && free@.len() == 0);
    response.consume(Ghost(expected))
}

fn admitted_delivery(id: u8, timing: Timing, cancel_first: bool) -> (out: Result<Option<u8>,()>)
    ensures out == Ok(Some(id)),
{
    let value = fifo::roundtrip(id);
    let available = credits::pass(cancel_first);
    assert(available == 1);
    path(Some(value), timing, false)
}
}
fn main() {}

mod quota {
    include!("../../verus-async/proofs/budget.rs");
}
verus! {
// The exhausted checkpoint wakes before returning Pending. A cancellation
// may arrive between those actions. Otherwise service the sole queued turn.
fn checkpoint_cleanup(cancel: bool, quota: u32)
    requires quota > 0,
{
    let mut queue = VecDeque::<usize>::new();
    let mut slot = Some(0usize);
    let mut free = Vec::<usize>::new();
    enqueue_task(&mut queue, 0);
    assert(queue@ =~= seq![0usize]);
    let (state, job) = lease(State::Queued, &mut queue, &mut slot);
    let (_, wake) = quota::charge(0);
    assert(wake);
    let (notified, _, extra) = apply(state, Event::Wake);
    assert(notified == State::Notified && !extra);
    let before = if cancel { apply(notified, Event::Cancel).0 } else { notified };
    let next = return_pending(before, job, &mut queue, &mut slot, &mut free);
    if !cancel {
        let (running, _) = lease(next, &mut queue, &mut slot);
        let (_, defer) = quota::charge(quota);
        assert(!defer);
        let (done, effect, again) = apply(running, Event::Ready);
        assert(done == State::Terminal && effect == Effect::Complete && !again);
        release_index(&slot, &mut free, job);
    }
    assert(free@ =~= seq![0usize]);
    assert(queue@.len() == 0 && slot.is_none());
}
}

verus! {
// One generation, an arbitrary finite number of checkpoints and a typed
// reply. Each outstanding ticket is eventually serviced here by lease.
// cancel_at names a completed work count, sampled only at yield boundaries.
fn finite_service<T>(value: T, work: u32, quota: u32, cancel_at: u32)
    -> (out: (u32, Option<T>))
    requires quota > 0,
    ensures
        out.0 <= work,
        out.0 == work ==> out.1 == Some(value),
        out.0 < work ==> out.1.is_none() && out.0 == cancel_at,
{
    let mut reply = channel::Cell::<T>::new();
    let waiting = reply.register_check();
    assert(waiting);
    let mut queue = VecDeque::<usize>::new();
    let mut slot = Some(0usize);
    let mut free = Vec::<usize>::new();
    enqueue_task(&mut queue, 0);
    assert(queue@ =~= seq![0usize]);
    let (running, job) = lease(State::Queued, &mut queue, &mut slot);
    let mut done = 0u32;
    let mut remaining = quota;
    while done < work
        invariant
            done <= work, remaining <= quota, quota > 0,
            job == 0, running == State::Running,
            slot.is_none(), free@.len() == 0, queue@.len() == 0,
            reply.empty(),
        decreases work - done, if remaining == 0 { 1int } else { 0int },
    {
        let (next, exhaust) = quota::charge(remaining);
        if !exhaust {
            remaining = next;
            done += 1;
        } else {
            let (notified, _, extra) = apply(running, Event::Wake);
            assert(notified == State::Notified && !extra);
            if done == cancel_at {
                let (cancel, _, _) = apply(notified, Event::Cancel);
                let end = return_pending(cancel, job, &mut queue, &mut slot, &mut free);
                assert(end == State::Terminal && free@ =~= seq![0usize]);
                assert(queue@.len() == 0 && slot.is_none());
                reply.resolve(None);
                return (done, reply.consume(Ghost(None)));
            }
            let queued = return_pending(notified, job, &mut queue, &mut slot, &mut free);
            let (resumed, same) = lease(queued, &mut queue, &mut slot);
            assert(resumed == running && same == job);
            remaining = quota;
        }
    }
    let ghost expected = Some(value);
    reply.resolve(Some(value));
    let (end, effect, extra) = apply(running, Event::Ready);
    assert(end == State::Terminal && effect == Effect::Complete && !extra);
    release_index(&slot, &mut free, job);
    assert(free@ =~= seq![0usize] && queue@.len() == 0 && slot.is_none());
    (done, reply.consume(Ghost(expected)))
}
}

verus! {
// The receiver registered a new waker on a spurious repoll. After the
// publisher unlocks, notification can race observation and unregistration.
// The returned boolean distinguishes a wake from receiver-side disposal.
fn observer_race<T, W>(payload: Option<T>, old_waker: W, replacement: W,
                       notify_first: bool) -> (out: (Option<T>, W, W, bool))
    ensures out.0 == payload, out.1 == old_waker,
        out.2 == replacement, out.3 == notify_first,
{
    let ghost expected = payload;
    let mut cell = channel::Cell::new();
    let mut waiter = None;
    let empty = register(&mut waiter, old_waker);
    assert(empty.is_none());
    let pending = cell.register_check();
    assert(pending);
    let previous = register(&mut waiter, replacement).unwrap();
    cell.resolve(payload);
    if notify_first {
        let wake = claim(&mut waiter).unwrap();
        let value = cell.consume(Ghost(expected));
        let removed = claim(&mut waiter);
        assert(removed.is_none());
        (value, previous, wake, true)
    } else {
        let value = cell.consume(Ghost(expected));
        let removed = claim(&mut waiter).unwrap();
        let wake = claim(&mut waiter);
        assert(wake.is_none());
        (value, previous, removed, false)
    }
}
}

verus! {
// Compose the reservation and reply witness with physical ticket capacity.
// Peer completion is on a different slot. Ticket dispatch is represented
// separately from the serial transfer, with the given valid-peer premise.
fn stolen_ticket<T>(value:T, source:usize, destination:usize, cap:usize,
                    peer_finishes:bool, early:bool, late:bool, abandoned:bool,
                    id:usize, peers:[u8;8], schedule:u8)
    -> (out:(Option<T>,Option<T>,usize))
    requires 0 < source <= cap, destination < cap, peer_finishes ==> destination > 0,
             fifo::valid_peers(peers, id), schedule <= 2,
    ensures out.0 == (if early || abandoned {None} else {Some(value)}),
            out.1 == (if !early && abandoned {Some(value)} else {None}),
            out.2 == id,
{
    let mut free = Vec::new();
    free.push(id);
    let slot = fifo::start_ticket(&mut free, peers);
    let (src, dst, observed, discarded) = parent::stolen_resolution(
        value, source, destination, cap, peer_finishes, early, late, abandoned,
    );
    assert(src == source && dst <= destination);
    let mut local = 1usize;
    let retired = fifo::finish_ticket(slot, schedule, &mut local, &mut free);
    assert(local == 0 && free@ =~= seq![id]);
    let next = fifo::reuse_ticket(&mut free, retired);
    assert(free@.len() == 0);
    (observed, discarded, next)
}
}
