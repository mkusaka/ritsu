//! Movable and fixed admission share one bounded atomic ticket word per
//! lane. A claimed bit remains unavailable through task retirement.
use super::{
    reply::{Handle, Observer},
    sleeper::{Sleeper, Unparker},
    Inline, SpawnError, SpawnErrorKind, Vacancy,
};
use crate::{io::worker::Driver, marks::Marks, ticket_executor::TicketExecutor};
use std::{
    future::Future,
    sync::{
        atomic::{fence, AtomicBool, AtomicU8, AtomicUsize, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread,
};
use verus_memory::{AtomicSlot, IndexQueue};

include!("seat.rs");
include!("idle.rs");
include!("handoff_steps.rs");
macro_rules! items { ($($i:item)*) => { $($i)* }; }
handoff_steps!(items);
include!("victim_steps.rs");
victim_steps!(items);

// Shared by the inbox and every lease on it.
//
// Lanes are allocated in chunks on demand and never move or go away, so a
// reader needs no lock.
struct Lanes {
    chunks: Box<[OnceLock<Box<[Lane]>>]>,
    // Lanes in use, always a whole number of chunks or all of them.
    grown: AtomicUsize,
    capacity: usize,
    // Stands in for a lane without storage. It is never free nor holds a job.
    absent: Lane,
    vacancy: Arc<Vacancy>,
    // Waiters for this inbox alone.
    pinned: Arc<Vacancy>,
}
const CHUNK: usize = 8;
const SEATS: usize = CHUNK * IndexQueue::CAPACITY;
impl Lanes {
    // Includes the lanes without storage.
    fn len(&self) -> usize {
        self.capacity.div_ceil(IndexQueue::CAPACITY)
    }
    fn grown(&self) -> usize {
        self.grown.load(Ordering::Acquire)
    }
    fn iter(&self) -> impl Iterator<Item = &Lane> {
        (0..self.grown()).map(|lane| &self[lane])
    }
}
impl std::ops::Index<usize> for Lanes {
    type Output = Lane;
    fn index(&self, lane: usize) -> &Lane {
        let chunk = self.chunks[lane / CHUNK].get();
        chunk.map_or(&self.absent, |chunk| &chunk[lane % CHUNK])
    }
}
// Also reached by a thief returning a lease it did not use. A waiter could
// have mistaken that temporary claim for saturation.
fn released(lanes: &Lanes) {
    lanes.vacancy.released();
    lanes.pinned.offered();
}

const _: () = assert!(IndexQueue::CAPACITY == 7);
impl Inbox {
    // A lease or ticket exists only for a position with storage.
    fn slot(&self, position: usize) -> (&Slots, usize) {
        let chunk = self.slots[position / SEATS].get().expect("leased seat");
        (chunk, position % SEATS)
    }
    // The writing producer owns the slot until publication. Successful
    // pop, steal or failed publication transfers it to exactly one taker.
    // The atomic cell acquires its claim before a release publication.
    fn take(&self, position: usize) -> Inline {
        let (slots, position) = self.slot(position);
        match slots {
            Slots::Atomic(cells) => take_slot(&cells[position]),
            Slots::Legacy(cells) => {
                take_legacy(&mut cells[position].try_lock().expect("exclusive ticket"))
            }
        }
    }
    // Closure can race publication. Return the unstarted task in that case.
    fn publish(&self, position: usize, task: Inline, movable: bool) -> Result<(), Inline> {
        let (lane, id) = locate(position);
        let ready = &self.lanes[lane].ready;
        let (slots, offset) = self.slot(position);
        match slots {
            Slots::Atomic(cells) => stage_slot(&cells[offset], task),
            Slots::Legacy(cells) => stage_legacy(
                &mut cells[offset].try_lock().expect("exclusive lease"),
                task,
            ),
        }
        let published = if movable {
            ready.try_push(id)
        } else {
            ready.try_push_local(id)
        };
        if published.is_err() {
            // A free bit implies room in the queue, so only closure can
            // refuse this ticket. The producer still owns the slot.
            debug_assert!(ready.is_closed());
            return Err(self.take(position));
        }
        self.work.set(lane);
        Ok(())
    }
}

enum Slots {
    Legacy(Box<[Mutex<Option<Inline>>]>),
    Atomic(Box<[AtomicSlot<Inline>]>),
}
impl Slots {
    fn new(atomic: bool, count: usize) -> Self {
        if atomic {
            Self::Atomic((0..count).map(|_| AtomicSlot::new()).collect())
        } else {
            Self::Legacy((0..count).map(|_| Mutex::new(None)).collect())
        }
    }
}

// Why the inbox may not add a chunk at the moment.
#[derive(Default)]
struct Growth {
    closed: bool,
    // Someone tries to claim every seat.
    sealed: bool,
}
pub(super) struct Inbox {
    lanes: Arc<Lanes>,
    // Lanes that may hold a job.
    work: Marks,
    // Otherwise every job is pinned and peers have nothing to look for.
    stealing: bool,
    slots: Box<[OnceLock<Slots>]>,
    atomic: bool,
    // Held while adding a chunk, so closing cannot miss one.
    growth: Mutex<Growth>,
    capacity: usize,
    wake_limit: usize,
    owner: OnceLock<Unparker>,
    hint: AtomicUsize,
    published: AtomicBool,
    // Refuse new jobs. The worker keeps serving those it has.
    refusing: AtomicBool,
    idle: Idle,
}
impl Inbox {
    #[cfg(test)]
    fn new(capacity: usize, atomic: bool, wake_limit: usize) -> Self {
        Self::sharing(capacity, atomic, wake_limit, true, Arc::default())
    }
    pub(super) fn sharing(
        capacity: usize,
        atomic: bool,
        wake_limit: usize,
        stealing: bool,
        vacancy: Arc<Vacancy>,
    ) -> Self {
        let chunks = capacity.div_ceil(SEATS);
        let inbox = Self {
            lanes: Arc::new(Lanes {
                chunks: (0..chunks).map(|_| OnceLock::new()).collect(),
                grown: AtomicUsize::new(0),
                capacity,
                absent: Lane::new(0),
                vacancy,
                pinned: Arc::default(),
            }),
            work: Marks::new(capacity.div_ceil(IndexQueue::CAPACITY)),
            stealing,
            capacity,
            wake_limit,
            slots: (0..chunks).map(|_| OnceLock::new()).collect(),
            atomic,
            growth: Mutex::default(),
            owner: OnceLock::new(),
            hint: AtomicUsize::new(0),
            published: AtomicBool::new(false),
            refusing: AtomicBool::new(false),
            idle: Idle::default(),
        };
        // The first lane also tells whether the inbox is closed.
        inbox.grow(0);
        inbox
    }
    // Add a chunk unless the inbox differs from what the caller saw. Return
    // whether another look for a seat is worthwhile.
    fn grow(&self, seen: usize) -> bool {
        if seen == self.lanes.len() {
            return false;
        }
        let growth = self.growth.lock().unwrap();
        if growth.closed || growth.sealed {
            return false;
        }
        if self.lanes.grown() == seen {
            let chunk = seen / CHUNK;
            let left = self.capacity - chunk * SEATS;
            let lanes = (0..left.min(SEATS))
                .step_by(IndexQueue::CAPACITY)
                .map(|base| Lane::new(left - base))
                .collect::<Box<[_]>>();
            let grown = seen + lanes.len();
            let slots = Slots::new(self.atomic, left.min(SEATS));
            assert!(self.slots[chunk].set(slots).is_ok());
            assert!(self.lanes.chunks[chunk].set(lanes).is_ok());
            self.lanes.grown.store(grown, Ordering::Release);
        }
        true
    }
    pub(super) fn bind(&self, owner: Unparker) {
        assert!(self.owner.set(owner).is_ok(), "one owner per inbox");
    }
    fn signal(&self, thief: bool) -> bool {
        if self.idle.should_signal(thief) {
            if let Some(owner) = self.owner.get() {
                owner.unpark();
                return true;
            }
        }
        false
    }
    pub(super) fn close(&self) {
        {
            let mut growth = self.growth.lock().unwrap();
            growth.closed = true;
            for lane in self.lanes.iter() {
                lane.ready.close();
            }
        }
        Idle::published();
        self.signal(false);
    }
    fn claim(&self) -> Option<Lease> {
        // A hint can race with any claim or release. Always wrap the full
        // scan before reporting saturation, including the last short lane.
        loop {
            let grown = self.lanes.grown();
            let start = self.hint.load(Ordering::Relaxed);
            for i in (start..grown).chain(0..start) {
                if let Some(lease) = Lease::claim(&self.lanes, i) {
                    if i != start {
                        self.hint.store(i, Ordering::Relaxed);
                    }
                    return Some(lease);
                }
            }
            if !self.grow(grown) {
                return None;
            }
        }
    }
    fn closed(&self) -> bool {
        self.lanes[0].ready.is_closed()
    }
    pub(super) fn pinned(&self) -> &Arc<Vacancy> {
        &self.lanes.pinned
    }
    pub(super) fn refuse(&self) {
        self.refusing.store(true, Ordering::Release);
    }
    fn refusing(&self) -> bool {
        self.refusing.load(Ordering::Acquire) || self.closed()
    }
    // Seats with storage.
    fn seats(&self) -> usize {
        self.capacity.min(self.lanes.grown() * IndexQueue::CAPACITY)
    }
    // Only a snapshot, like vacant. Free bits exist only for seats with
    // storage. Count both over the same lanes, because growth adds more.
    pub(super) fn occupied(&self) -> usize {
        let grown = self.lanes.grown();
        let seats = self.capacity.min(grown * IndexQueue::CAPACITY);
        let free = |lane| self.lanes[lane].free.load(Ordering::Acquire).count_ones() as usize;
        seats - (0..grown).map(free).sum::<usize>()
    }
    // Only a snapshot. Submissions and steals can change it at once.
    fn vacant(&self) -> bool {
        let mut left = self.capacity;
        self.lanes.iter().all(|lane| {
            let mask = lane_mask(left);
            left = left.saturating_sub(IndexQueue::CAPACITY);
            lane.free.load(Ordering::Acquire) == mask
        })
    }
    // Whether a stolen job would find a seat. Only thieves need to know.
    fn has_room(&self) -> bool {
        let free = |lane: &Lane| lane.free.load(Ordering::Acquire) != 0;
        self.stealing
            && (free(&self.lanes[self.hint.load(Ordering::Relaxed)])
                || self.lanes.grown() < self.lanes.len()
                || self.lanes.iter().any(free))
    }
    // Owner only. Call reveal after work was briefly hidden from thieves.
    fn pop(&self, next: &mut usize, reveal: impl Fn()) -> Option<Inline> {
        for _ in 0..self.lanes.len() {
            let lane = self.work.next(*next)?;
            *next = advance(lane, self.lanes.len());
            let ready = &self.lanes[lane].ready;
            if let Some(id) = ready.try_pop() {
                return Some(self.take(restore(lane, id)));
            }
            if self.work.retire(lane, || ready.is_empty()) {
                reveal();
            }
        }
        None
    }
    // A producer can still be about to mark its lane, so look at them all.
    fn drain(&self) {
        for lane in 0..self.lanes.grown() {
            while let Some(id) = self.lanes[lane].ready.try_pop() {
                drop(self.take(restore(lane, id)));
            }
        }
    }
}

// While sealed no inbox adds a chunk, so a seat without storage needs no
// lease. Someone may take the seal for saturation, so offer room afterwards.
fn seal(pool: &[Inbox], sealed: bool) {
    for inbox in pool {
        inbox.growth.lock().unwrap().sealed = sealed;
        if !sealed {
            released(&inbox.lanes);
        }
    }
}

/// Claim every seat if no task holds one. Call after refusing admission.
///
/// A submission can pass the refusal check late, but it needs a seat. Owning
/// all of them therefore excludes it without a fence in each submission. A
/// seat in other hands is released later, which notifies the wait queue.
pub(super) fn claim_all(pool: &[Inbox]) -> Option<Vec<Lease>> {
    if !pool.iter().all(Inbox::vacant) {
        return None;
    }
    seal(pool, true);
    let mut held = Vec::new();
    for inbox in pool {
        let before = held.len();
        held.extend(std::iter::from_fn(|| inbox.claim()));
        if held.len() - before != inbox.seats() {
            drop(held);
            seal(pool, false);
            // A worker may have gone to sleep believing it was full.
            Idle::published();
            for inbox in pool {
                inbox.signal(false);
            }
            return None;
        }
    }
    Some(held)
}

pub(super) fn submit<F: Future + Send + 'static, O: Observer>(
    pool: &[Inbox],
    targets: impl Iterator<Item = usize>,
    mut future: F,
    movable: bool,
) -> Result<Handle<F::Output, O>, SpawnError<F>>
where
    F::Output: Send + 'static,
{
    let mut kind = SpawnErrorKind::Closed;
    for target in targets {
        let inbox = &pool[target];
        if inbox.refusing() {
            continue;
        }
        let Some(lease) = inbox.claim() else {
            kind = SpawnErrorKind::Full;
            continue;
        };
        let position = lease.position;
        let (task, join) = Inline::atomic(future, lease, inbox.wake_limit);
        if let Err(rejected) = inbox.publish(position, task, movable) {
            future = rejected.reclaim();
            continue;
        }
        // Only a scheduling hint. The owner always checks every lane
        // on its final scan before park and every 32nd busy tick.
        inbox.published.store(true, Ordering::Release);
        Idle::published();
        inbox.signal(false);
        if movable {
            recruit(pool, target);
        }
        return Ok(join);
    }
    Err(SpawnError::new(kind, future))
}

// Wake one idle thief after the fence that follows a publication.
fn recruit(pool: &[Inbox], source: usize) {
    for (peer, other) in pool.iter().enumerate() {
        if peer != source && other.signal(true) {
            break;
        }
    }
}

fn steal(pool: &[Inbox], id: usize, next: &mut (usize, usize)) -> Option<Inline> {
    if !pool[id].stealing {
        return None;
    }
    for _ in 0..pool.len() {
        let (victim, first) = *next;
        *next = next_victim(victim, first, pool.len(), pool[id].lanes.len());
        if victim == id {
            continue;
        }
        let source = &pool[victim];
        if !source.work.any() {
            continue;
        }
        // The first probe rotates over every (source, lane) pair.
        // Afterwards scan low lanes first for sparse sources.
        for step in 0..source.lanes.len() {
            let i = probe_lane(first, step);
            let lane = &source.lanes[i];
            if !lane.ready.has_movable() {
                continue;
            }
            let lease = pool[id].claim()?;
            let claim = if step == 0 {
                lane.ready.try_steal_oldest()
            } else {
                lane.ready.try_steal()
            };
            if let Some(ticket) = claim {
                let mut task = source.take(restore(i, ticket));
                task.transfer(lease);
                // The source might have fallen asleep at capacity while
                // we owned the stolen lease but had not returned it yet.
                Idle::published();
                source.signal(false);
                return Some(task);
            }
            // Returning the unused lease can run a waiter's callback. It may
            // block and consume the token of a wakeup this worker is about
            // to park on.
            drop(lease);
            Idle::restore_token();
        }
    }
    None
}

struct Owner<'a>(&'a Inbox);
impl Drop for Owner<'_> {
    fn drop(&mut self) {
        self.0.close();
        self.0.lanes.vacancy.closed();
        self.0.lanes.pinned.closed();
        // After close no lane can refill.
        self.0.drain();
    }
}

pub(super) fn drive(pool: &[Inbox], id: usize, capacity: usize, driver: Option<Driver>) {
    let owner = Owner(&pool[id]);
    let mut sleeper = Sleeper::new(driver);
    let mut executor = TicketExecutor::woken_by(capacity, sleeper.unparker());
    let mut lane = 0;
    let mut victim = ((id + 1) % pool.len(), 0);
    let mut armed = false;
    let mut turns = 0u8;
    let mut warm = false;
    let mut draining = true;
    let reveal = || {
        Idle::published();
        if pool[id].stealing {
            recruit(pool, id);
        }
    };
    while !owner.0.closed() {
        if executor.available() > 0 {
            let full_scan = scan_peers(armed, turns);
            // After a full busy cycle the local scan goes first. If it took a
            // local job, try peers first on turn one so a source with
            // a blocked owner can progress under continuous arrivals.
            let preferred = if pool.len() > 1 && prefer_peer(armed, turns, draining, warm) {
                steal(pool, id, &mut victim)
            } else {
                None
            };
            let job = preferred.or_else(|| {
                let hinted = !draining && owner.0.published.load(Ordering::Acquire);
                if scan_local(full_scan, draining, hinted) {
                    if hinted {
                        owner.0.published.store(false, Ordering::Relaxed);
                    }
                    let local = owner.0.pop(&mut lane, reveal);
                    draining = local.is_some();
                    if draining {
                        return local;
                    }
                }
                if full_scan {
                    steal(pool, id, &mut victim)
                } else {
                    None
                }
            });
            let Ok(job) = accept_claim(job, owner.0.closed()) else {
                break;
            };
            if let Some(job) = job {
                if armed {
                    owner.0.idle.leave();
                    armed = false;
                }
                if job.embedded() {
                    assert!(executor.try_spawn_embedded(job));
                } else {
                    assert!(executor.try_spawn_inline(job));
                }
            }
        }
        if armed {
            // The final scan may have run a waiter's callback after losing a
            // steal. That path leaves a token, so this returns and rescans.
            // Otherwise no user code ran since the failed tick, and a racing
            // ready ticket left its own token.
            // The token of a driver is private. No callback can consume it,
            // so there a signal is still pending without the restoration.
            sleeper.park();
            owner.0.idle.leave();
            armed = false;
            turns = 0;
            warm = false;
            continue;
        }
        // A readiness callback may have blocked across shutdown.
        if sleeper.pass() && owner.0.closed() {
            break;
        }
        if executor.try_tick() {
            turns = next_turn(turns);
            warm |= turns == 0;
            continue;
        }
        let physical = executor.available() > 0;
        let can_steal = || physical && owner.0.has_room();
        let available = can_steal();
        owner.0.idle.arm(available);
        // If a thief returned the final source credit before seeing
        // our full marker, re-register as an eligible destination.
        if refresh_capacity(available, !available && can_steal()) {
            owner.0.idle.leave();
            continue;
        }
        armed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancelled, LocalExecutor};

    #[test]
    fn search_visits_every_marked_queue_once_from_any_start() {
        for queues in [1, 63, 64, 65, 200] {
            let marks = Marks::new(queues);
            assert_eq!(marks.next(0), None);
            assert!(!marks.any());
            let chosen: Vec<_> = (0..queues).filter(|q| q % 9 == 0 || q % 64 == 63).collect();
            chosen.iter().for_each(|&q| marks.set(q));
            for from in 0..queues {
                let mut expected = chosen.clone();
                let split = expected.iter().filter(|&&q| q < from).count();
                expected.rotate_left(split);
                let mut at = from;
                let found: Vec<_> = (0..chosen.len())
                    .map(|_| {
                        let queue = marks.next(at).unwrap();
                        at = (queue + 1) % queues;
                        queue
                    })
                    .collect();
                assert_eq!(found, expected);
            }
            assert!(marks.retire(chosen[0], || false));
            assert_eq!(marks.next(0), Some(chosen[0]));
            for &queue in &chosen {
                assert!(!marks.retire(queue, || true));
            }
            assert!(!marks.any());
        }
    }

    #[test]
    fn captured_withdrawal_cannot_repoll_a_reused_seat() {
        use std::{
            future::poll_fn,
            sync::mpsc,
            task::{Poll, Waker},
        };
        for limit in [0, usize::MAX] {
            let pool = [Inbox::new(1, true, limit), Inbox::new(1, true, limit)];
            let mut ex = TicketExecutor::with_capacity(1);
            let (tx, rx) = mpsc::channel::<Handle<Arc<()>, Waker>>();
            let (signal, waiter) = mpsc::channel();
            let token = Arc::new(());
            let result = token.clone();
            let handle = submit::<_, Waker>(
                &pool,
                std::iter::once(0),
                async move {
                    let join = rx.try_recv().unwrap();
                    let (worker, old) = join.take_withdrawal().unwrap();
                    assert!(matches!(old, verus_async::join::Slot::Waiting(None)));
                    signal.send(worker.unwrap()).unwrap();
                    result
                },
                true,
            )
            .unwrap();
            let job = steal(&pool, 1, &mut (0, 0)).unwrap();
            assert!(pool[0].claim().is_some());
            assert!(pool[1].claim().is_none());
            let old_storage = handle.abort_handle();
            tx.send(handle).unwrap();
            if job.embedded() {
                assert!(ex.try_spawn_embedded(job));
            } else {
                assert!(ex.try_spawn_inline(job));
            }
            assert!(ex.try_tick());
            assert_eq!(ex.available(), 1);
            assert_eq!(Arc::strong_count(&token), 1);
            let late = waiter.try_recv().unwrap();
            let embedded = usize::from(limit != 0);
            assert_eq!(old_storage.storage_count(), embedded);
            let (send, events) = mpsc::channel();
            let join = submit::<_, Waker>(
                &pool,
                std::iter::once(1),
                poll_fn(move |cx| {
                    send.send(cx.waker().clone()).unwrap();
                    Poll::<()>::Pending
                }),
                false,
            )
            .unwrap();
            let current = join.abort_handle();
            assert!(!old_storage.same_storage(&current));
            let replacement = pool[1].pop(&mut 0, || ()).unwrap();
            if replacement.embedded() {
                assert!(ex.try_spawn_embedded(replacement));
            } else {
                assert!(ex.try_spawn_inline(replacement));
            }
            assert!(ex.try_tick());
            let fresh = events.try_recv().unwrap();
            assert!(!late.will_wake(&fresh));
            let copies = vec![late.clone(); 7];
            assert_eq!(old_storage.storage_count(), embedded * 8);
            let retained = current.storage_count();
            thread::scope(|scope| {
                scope.spawn(move || {
                    for old in copies {
                        old.wake();
                    }
                });
                old_storage.abort();
                late.wake_by_ref();
            });
            assert_eq!(old_storage.storage_count(), embedded);
            assert_eq!(current.storage_count(), retained);
            assert!(!ex.try_tick());
            fresh.wake();
            assert!(ex.try_tick());
            assert!(events.try_recv().is_ok());
            drop(join);
            assert!(ex.try_tick());
            assert_eq!(ex.available(), 1);
            drop(ex);
            assert_eq!(current.storage_count(), 0);
            late.wake();
            assert_eq!(old_storage.storage_count(), 0);
            old_storage.abort();
            assert!(pool[1].claim().is_some());
        }
    }

    #[test]
    fn hot_lanes_cannot_starve_an_older_movable_ticket() {
        for atomic in [false, true] {
            let pool = [
                Inbox::new(21, atomic, 0),
                Inbox::new(21, atomic, 0),
                Inbox::new(21, atomic, 0),
            ];
            let mut joins = Vec::new();
            let target = Arc::new(());
            for victim in 0..2 {
                for position in 0..21 {
                    let guard = (victim == 1 && position == 19).then(|| target.clone());
                    let movable = position != 14;
                    joins.push(
                        submit::<_, std::task::Waker>(
                            &pool,
                            [victim].into_iter(),
                            async move { drop(guard) },
                            movable,
                        )
                        .unwrap(),
                    );
                }
            }
            // Both sources stay full. A fixed head at position 14 cannot
            // hide the fifth movable job in the third lane.
            let mut cursor = (0, 0);
            for attempt in 1..=30 {
                assert_eq!(Arc::strong_count(&target), 2);
                drop(steal(&pool, 2, &mut cursor).unwrap());
                if attempt == 30 {
                    assert_eq!(Arc::strong_count(&target), 1);
                }
                joins.push(
                    submit::<_, std::task::Waker>(&pool, [0, 1].into_iter(), async {}, true)
                        .unwrap(),
                );
            }
            for inbox in &pool {
                drop(Owner(inbox));
            }
            let ex = LocalExecutor::new();
            for join in joins {
                assert_eq!(ex.run_until(join), Err(Cancelled.into()));
            }
        }
    }

    #[test]
    fn source_close_chooses_exactly_one_cleanup_path() {
        for atomic in [false, true] {
            for movable in [false, true] {
                for early in [false, true] {
                    let inbox = Inbox::new(15, atomic, 0);
                    let owner = Owner(&inbox);
                    let marker = Arc::new(());
                    let mut staged = Vec::new();
                    for position in 0..15 {
                        let lease = inbox.claim().unwrap();
                        assert_eq!(lease.position, position);
                        let token = marker.clone();
                        staged.push(Inline::atomic::<_, std::task::Waker>(
                            async move { drop(token) },
                            lease,
                            if position % 2 == 0 { 0 } else { usize::MAX },
                        ));
                    }
                    if early {
                        inbox.close();
                    }
                    let mut observers = Vec::new();
                    for (position, (task, join)) in staged.into_iter().enumerate() {
                        let result = inbox.publish(position, task, movable);
                        if early {
                            drop(result.unwrap_err());
                            drop(join);
                        } else {
                            assert!(result.is_ok());
                            observers.push(join);
                        }
                    }
                    assert_eq!(Arc::strong_count(&marker), if early { 1 } else { 16 });
                    inbox.close();
                    for lane in inbox.lanes.iter() {
                        assert!(lane.ready.try_steal().is_none());
                        assert!(lane.ready.try_steal_oldest().is_none());
                    }
                    drop(owner);
                    assert_eq!(Arc::strong_count(&marker), 1);
                    let ex = LocalExecutor::new();
                    for observer in observers {
                        assert_eq!(ex.run_until(observer), Err(Cancelled.into()));
                    }
                    for (index, lane) in inbox.lanes.iter().enumerate() {
                        assert!(lane.ready.is_empty());
                        assert_eq!(lane.free.load(Ordering::Acquire), lane_mask(15 - index * 7));
                    }
                }
            }
        }
    }

    #[test]
    fn concurrent_growth_grants_each_seat_once() {
        let threads = if cfg!(miri) { 2 } else { 4 };
        for capacity in [1, 56, 57, 300] {
            let inbox = Inbox::new(capacity, true, 0);
            assert_eq!(inbox.lanes.iter().count(), capacity.min(56).div_ceil(7));
            let leases = std::sync::Mutex::new(Vec::new());
            thread::scope(|scope| {
                for _ in 0..threads {
                    scope.spawn(|| {
                        while let Some(lease) = inbox.claim() {
                            leases.lock().unwrap().push(lease);
                        }
                    });
                }
            });
            let mut seats: Vec<_> = leases
                .lock()
                .unwrap()
                .iter()
                .map(|lease| lease.position)
                .collect();
            seats.sort_unstable();
            assert_eq!(seats, (0..capacity).collect::<Vec<_>>());
        }
    }

    #[test]
    fn closing_or_claiming_everything_stops_growth() {
        let pool = [Inbox::new(300, true, 0), Inbox::new(300, true, 0)];
        let held = claim_all(&pool).unwrap();
        assert_eq!(held.len(), 2 * SEATS);
        assert!(pool[0].claim().is_none());
        drop(held);
        // Still sealed. A failed attempt, or a closed inbox, decides later.
        let one = pool[1].claim().unwrap();
        assert!(claim_all(&pool).is_none());
        drop(one);
        pool[0].growth.lock().unwrap().sealed = false;
        let seats: Vec<_> = (0..=SEATS).map(|_| pool[0].claim().unwrap()).collect();
        assert_eq!(pool[0].lanes.grown(), 2 * CHUNK);
        pool[0].close();
        assert!(pool[0].lanes.iter().all(|lane| lane.ready.is_closed()));
        assert!(!pool[0].grow(2 * CHUNK));
        drop(seats);
    }

    #[test]
    fn short_lanes_never_grant_past_the_flat_payload_array() {
        for capacity in 1..=23 {
            let inbox = Inbox::new(capacity, true, 0);
            let mut held = Vec::new();
            for expected in 0..capacity {
                let lease = inbox.claim().unwrap();
                assert_eq!(lease.position, expected);
                held.push(lease);
            }
            assert!(inbox.claim().is_none());
            for _ in 0..capacity {
                let old = held.remove(0);
                let expected = old.position;
                drop(old);
                let replacement = inbox.claim().unwrap();
                assert_eq!(replacement.position, expected);
                held.push(replacement);
            }
        }
    }

    #[test]
    fn embedded_between_routed_jobs_ignores_escaped_signals() {
        use std::{
            future::poll_fn,
            sync::mpsc,
            task::{Poll, Waker},
        };
        let mut executor = TicketExecutor::with_capacity(1);
        let first = executor.try_spawn(async {}).ok().unwrap();
        assert!(executor.try_tick());
        let inbox = Inbox::new(1, true, usize::MAX);
        let (send, receive) = mpsc::channel();
        let mut initial = true;
        let (job, join) = Inline::atomic::<_, Waker>(
            poll_fn(move |cx| {
                if std::mem::take(&mut initial) {
                    send.send(cx.waker().clone()).unwrap();
                    Poll::Pending
                } else {
                    Poll::Ready(42)
                }
            }),
            inbox.claim().unwrap(),
            usize::MAX,
        );
        assert!(executor.try_spawn_embedded(job));
        assert!(executor.try_tick());
        let escaped = receive.try_recv().unwrap();
        first.abort();
        assert!(!executor.try_tick());
        escaped.wake_by_ref();
        assert!(executor.try_tick());
        assert_eq!(LocalExecutor::new().run_until(join), Ok(42));
        let (send, receive) = mpsc::channel();
        let last = executor
            .try_spawn(async move { send.send(()).unwrap() })
            .ok()
            .unwrap();
        escaped.wake();
        first.abort();
        assert!(executor.try_tick());
        receive.try_recv().unwrap();
        assert!(!executor.try_tick());
        drop(last);
    }

    #[test]
    fn closed_offer_returns_unstarted_body_and_partial_lane_credit() {
        struct Body {
            lanes: Arc<Lanes>,
            observed: Arc<AtomicU8>,
        }
        impl Drop for Body {
            fn drop(&mut self) {
                // The producer still owns this bit while destroying the body.
                let free = self.lanes[1].free.load(Ordering::Acquire);
                self.observed.store(free, Ordering::Release);
            }
        }
        for movable in [true, false] {
            for limit in [0, usize::MAX] {
                let inbox = Inbox::new(8, true, limit);
                let held: Vec<_> = (0..7).map(|_| inbox.claim().unwrap()).collect();
                let lease = inbox.claim().unwrap();
                let position = lease.position;
                assert_eq!(position, 7);
                let observed = Arc::new(AtomicU8::new(u8::MAX));
                let body = Body {
                    lanes: inbox.lanes.clone(),
                    observed: observed.clone(),
                };
                let (job, join) = Inline::atomic::<_, std::task::Waker>(
                    async move {
                        drop(body);
                    },
                    lease,
                    limit,
                );
                inbox.close();
                drop(inbox.publish(position, job, movable).unwrap_err());
                assert_eq!(observed.load(Ordering::Acquire), 0);
                assert_eq!(inbox.lanes[1].free.load(Ordering::Acquire), 1);
                assert_eq!(inbox.lanes[0].free.load(Ordering::Acquire), 0);
                assert!(inbox.pop(&mut 0, || ()).is_none());
                assert_eq!(LocalExecutor::new().run_until(join), Err(Cancelled.into()));
                drop(held);
            }
        }
    }

    #[test]
    fn shutdown_of_parked_stolen_job_releases_after_drop_before_observation() {
        use std::{
            pin::Pin,
            task::{Context, Poll, Wake, Waker},
        };
        struct Watch {
            lanes: Arc<Lanes>,
            dropped: AtomicU8,
            observed: AtomicU8,
        }
        impl Wake for Watch {
            fn wake(self: Arc<Self>) {
                let free = self.lanes[0].free.load(Ordering::Acquire);
                self.observed.store(free, Ordering::Release);
            }
        }
        struct Park {
            watch: Arc<Watch>,
            wake: Option<Waker>,
            fail: bool,
        }
        impl Future for Park {
            type Output = ();
            fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
                assert!(self.wake.replace(cx.waker().clone()).is_none());
                Poll::Pending
            }
        }
        impl Drop for Park {
            fn drop(&mut self) {
                self.wake.take().unwrap().wake();
                let free = self.watch.lanes[0].free.load(Ordering::Acquire);
                self.watch.dropped.store(free, Ordering::Release);
                if self.fail {
                    panic!("parked destructor");
                }
            }
        }
        for limit in [0, usize::MAX] {
            for fail in [false, true] {
                let pool = [Inbox::new(1, true, limit), Inbox::new(1, true, limit)];
                let mut ex = TicketExecutor::with_capacity(1);
                let watch = Arc::new(Watch {
                    lanes: pool[1].lanes.clone(),
                    dropped: AtomicU8::new(255),
                    observed: AtomicU8::new(255),
                });
                let task = Park {
                    watch: watch.clone(),
                    wake: None,
                    fail,
                };
                let mut join = submit::<_, Waker>(&pool, [0].into_iter(), task, true).unwrap();
                let observer = Waker::from(watch.clone());
                assert!(Pin::new(&mut join)
                    .poll(&mut Context::from_waker(&observer))
                    .is_pending());
                let weak = join.abort_handle();
                let job = steal(&pool, 1, &mut (0, 0)).unwrap();
                if job.embedded() {
                    assert!(ex.try_spawn_embedded(job));
                } else {
                    assert!(ex.try_spawn_inline(job));
                }
                assert!(ex.try_tick());
                assert!(!ex.try_tick());
                pool[1].close();
                drop(ex);
                assert_eq!(watch.dropped.load(Ordering::Acquire), 0);
                assert_eq!(watch.observed.load(Ordering::Acquire), 1);
                let error = LocalExecutor::new().run_until(join).unwrap_err();
                assert_eq!(error.is_panic(), fail);
                assert_eq!(weak.storage_count(), 0);
                weak.abort();
            }
        }
    }

    #[test]
    fn refused_publication_recovers_the_future_and_its_seat() {
        for atomic in [false, true] {
            for limit in [0, usize::MAX] {
                let inbox = Inbox::new(1, atomic, limit);
                let marker = Arc::new(());
                let body = std::future::ready(marker.clone());
                let lease = inbox.claim().unwrap();
                let (job, join) =
                    Inline::atomic::<_, std::task::Waker>(body, lease, inbox.wake_limit);
                inbox.close();
                let rejected = inbox.publish(0, job, true).unwrap_err();
                assert!(inbox.claim().is_none());
                let body = rejected.reclaim::<std::future::Ready<Arc<()>>>();
                assert!(inbox.claim().is_some());
                drop(join);
                assert_eq!(Arc::strong_count(&marker), 2);
                assert!(Arc::ptr_eq(&body.into_inner(), &marker));
            }
        }
    }

    #[test]
    fn a_transfer_can_fill_two_seats_before_returning_the_origin() {
        use std::{future::pending, task::Waker};

        let pool = [Inbox::new(1, true, 0), Inbox::new(1, true, 0)];
        let first = submit::<_, Waker>(&pool, 0..2, pending::<()>(), true).unwrap();
        // Stop the thief between its successful claim and transfer.
        let destination = pool[1].claim().unwrap();
        let index = pool[0].lanes[0].ready.try_steal_oldest().unwrap();
        let mut stolen = pool[0].take(restore(0, index));
        let Err(rejected) = submit::<_, Waker>(&pool, 0..2, pending::<()>(), true) else {
            panic!("both seats are reserved")
        };
        assert!(rejected.is_full());
        stolen.transfer(destination);
        let second = submit::<_, Waker>(&pool, 0..2, rejected.into_inner(), true).unwrap();
        assert!(!pool[0].vacant() && !pool[1].vacant());
        drop(stolen);
        drop(pool[0].pop(&mut 0, || ()).unwrap());
        assert!(pool.iter().all(Inbox::vacant));
        let ex = LocalExecutor::new();
        assert_eq!(ex.run_until(first), Err(Cancelled.into()));
        assert_eq!(ex.run_until(second), Err(Cancelled.into()));
    }

    #[test]
    fn close_between_steal_and_install_returns_destination_lease() {
        let pool = [Inbox::new(1, true, 0), Inbox::new(1, true, 0)];
        let join = submit::<_, std::task::Waker>(
            &pool,
            [0].into_iter(),
            async { panic!("closed worker polled") },
            true,
        )
        .unwrap();
        let job = steal(&pool, 1, &mut (0, 0));
        assert!(job.is_some());
        assert_eq!(pool[0].lanes[0].free.load(Ordering::Acquire), 1);
        assert_eq!(pool[1].lanes[0].free.load(Ordering::Acquire), 0);
        pool[1].close();
        let Err(discarded) = accept_claim(job, pool[1].closed()) else {
            panic!("admitted after close")
        };
        drop(discarded);
        assert_eq!(pool[1].lanes[0].free.load(Ordering::Acquire), 1);
        assert_eq!(LocalExecutor::new().run_until(join), Err(Cancelled.into()));
    }

    #[test]
    fn rejected_steal_frees_destination_before_reply_while_source_is_reused() {
        use std::{
            pin::Pin,
            task::{Context, Wake, Waker},
        };
        struct Watch {
            destination: Arc<Lanes>,
            source: Arc<Lanes>,
            observed: AtomicU8,
        }
        impl Wake for Watch {
            fn wake(self: Arc<Self>) {
                // Record the exact masks. Assertions here could be caught
                // by the runtime's user callback isolation.
                let dst = self.destination[1].free.load(Ordering::Acquire);
                let src = self.source[0].free.load(Ordering::Acquire);
                self.observed.store(dst | (src << 1), Ordering::Release);
            }
        }
        for limit in [0, usize::MAX] {
            let pool = [Inbox::new(8, true, limit), Inbox::new(8, true, limit)];
            let held: Vec<_> = (0..7).map(|_| pool[1].claim().unwrap()).collect();
            let watch = Arc::new(Watch {
                destination: pool[1].lanes.clone(),
                source: pool[0].lanes.clone(),
                observed: AtomicU8::new(0),
            });
            let waker = Waker::from(watch.clone());
            let mut join = submit::<_, Waker>(
                &pool,
                [0].into_iter(),
                async { panic!("rejected task ran") },
                true,
            )
            .unwrap();
            assert!(Pin::new(&mut join)
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            let job = steal(&pool, 1, &mut (0, 0)).unwrap();
            assert_eq!(pool[1].lanes[1].free.load(Ordering::Acquire), 0);
            let replacement =
                submit::<_, Waker>(&pool, [0].into_iter(), async { 42 }, false).unwrap();
            pool[1].close();
            let Err(discarded) = accept_claim(Some(job), pool[1].closed()) else {
                panic!("admitted after closure")
            };
            drop(discarded);
            // The first destination lane is still full and the original
            // source position belongs to the replacement.
            assert_eq!(watch.observed.load(Ordering::Acquire), 1 | (126 << 1));
            assert_eq!(pool[1].lanes[0].free.load(Ordering::Acquire), 0);
            assert_eq!(LocalExecutor::new().run_until(join), Err(Cancelled.into()));
            let mut executor = TicketExecutor::new();
            let current = pool[0].pop(&mut 0, || ()).unwrap();
            if current.embedded() {
                assert!(executor.try_spawn_embedded(current));
            } else {
                assert!(executor.try_spawn_inline(current));
            }
            executor.run();
            assert_eq!(LocalExecutor::new().run_until(replacement), Ok(42));
            assert_eq!(pool[0].lanes[0].free.load(Ordering::Acquire), 127);
            drop(held);
        }
    }

    #[test]
    fn a_missing_hint_under_continuous_ticks_cannot_hide_admission() {
        use std::{future::poll_fn, sync::mpsc, task::Poll, time::Duration};
        let rt = crate::Runtime::builder()
            .workers(1)
            .capacity(1024)
            .experimental_backend(crate::runtime::ExperimentalBackend::AtomicSlots)
            .build()
            .unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let ticks = count.clone();
        let (started, wait) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let hot = rt
            .spawn(poll_fn(move |cx| {
                let tick = ticks.fetch_add(1, Ordering::Relaxed);
                if tick == 2 {
                    started.send(()).unwrap();
                    gate.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                cx.waker().wake_by_ref();
                Poll::<()>::Pending
            }))
            .unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        let (send, received) = mpsc::channel();
        let next = rt
            .spawn(async move { send.send(count.load(Ordering::Relaxed)).unwrap() })
            .unwrap();
        let pool = rt.spawner();
        pool.atomic.as_ref().unwrap()[0]
            .published
            .store(false, Ordering::Relaxed);
        release.send(()).unwrap();
        // By tick 32 the next full scan admits the child. At most one
        // older self-wake is ahead of the child in the ticket FIFO.
        assert!(received.recv_timeout(Duration::from_secs(5)).unwrap() <= 33);
        hot.abort();
        let ex = LocalExecutor::new();
        ex.run_until(next).unwrap();
        assert_eq!(ex.run_until(hot), Err(Cancelled.into()));
    }
}
