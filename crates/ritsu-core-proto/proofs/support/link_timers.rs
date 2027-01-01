//! Connect timer-store selection, the role sample and the driver recheck.
#![feature(proc_macro_hygiene)]
mod deadline {
/* DEADLINE */
}
#[path = "crates/ritsu-core-proto/src/sys/alarm/arm.rs"]
mod arm;
use deadline::NEVER;
use vstd::prelude::*;
fn main() {}

verus! {
type Instant = u128;
type Duration = u128;
const DAY: Duration = 86_400_000_000_000;
trait ClockOps: Sized {
    spec fn nanos(&self) -> int;
    fn saturating_duration_since(self, begin: Instant) -> (out: Duration)
        ensures out == if self.nanos() > begin { self.nanos() - begin } else { 0int };
    fn as_nanos(&self) -> (out: u128) ensures out == self.nanos();
    fn from_nanos(n: u64) -> (out: Duration) ensures out == n;
}
impl ClockOps for u128 {
    spec fn nanos(&self) -> int { *self as int }
    fn saturating_duration_since(self, begin: Instant) -> Duration { self.saturating_sub(begin) }
    fn as_nanos(&self) -> u128 { *self }
    fn from_nanos(n: u64) -> Duration { n as u128 }
}
spec fn offset(begin: Instant, time: Instant) -> int {
    if time <= begin { 0 } else if time - begin >= u64::MAX { u64::MAX - 1 } else { time - begin }
}

enum Order { SeqCst }
use Order::SeqCst;
struct Slot { owner: usize, word: u64 }
impl Slot {
    fn load(&self, _: Order) -> (out: u64) ensures out == self.word { self.word }
}
struct Publication<'a> { begin: Instant, slot: &'a Slot, value: u64 }
impl<'a> Publication<'a> {
    spec fn same(&self, other: &Self) -> bool { self.begin == other.begin && self.slot == other.slot }
    spec fn valid(&self) -> bool { true }
    spec fn value(&self) -> u64 { self.value }
    fn read(&self) -> (v: u64) ensures v == self.value { self.value }
    fn write(&mut self, value: u64) ensures final(self).same(old(self)), final(self).value == value {
        self.value = value;
    }
}

struct Waiting { owner: usize, issued: u64, is_first: bool }
impl Waiting {
    // Waiting::add's ordered-store contract is checked by the timers root.
    // This cut observes one completed insertion and checks the publication slot it used.
    fn add(&self, due: Instant, p: &mut Publication) -> (out: ((Instant,u64), bool))
        requires self.owner == old(p).slot.owner,
        ensures out == ((due, self.issued), self.is_first), final(p).same(old(p)),
    { ((due, self.issued), self.is_first) }
}
// A visit is the recheck of one guard/publication pair, not evidence that
// any particular registration was due or that its waker was called.
mod detach {
    use super::*;
    pub(super) fn detach(waiting: &Waiting, now: Instant, visits: &mut Vec<(usize, Instant)>, p: &mut Publication)
        requires waiting.owner == old(p).slot.owner,
        ensures final(p).same(old(p)), final(visits)@ == old(visits)@.push((waiting.owner,now)),
    {
        visits.push((waiting.owner, now));
    }
}
struct Store<U> { first: Slot, waiting: Waiting, unused: U }
impl<U> Store<U> {
    fn read_first(&self) -> (out: u64) ensures out == self.sample()
    /* READ_FIRST */
    spec fn sample(&self) -> u64 { self.first.word }
}
struct Timers { begin: Instant, stores: Vec<Store<()>> }
struct Alarm { key: (Instant,u64), store: usize }
spec fn index(current: Option<usize>, n: nat) -> int {
    match current { Some(w) => w as int, None => n as int - 1 }
}
impl Timers {
    spec fn well_placed(&self) -> bool {
        self.stores.len() > 0 && forall|i: int| 0 <= i < self.stores.len() ==>
            (#[trigger] self.stores@[i]).first.owner == i && self.stores@[i].waiting.owner == i
    }
    spec fn representable(&self) -> bool {
        forall|i: int| 0 <= i < self.stores.len() && #[trigger] self.stores@[i].sample() != u64::MAX
            ==> self.begin + self.stores@[i].sample() <= u128::MAX
    }

    fn publication<'a>(&self, store: &'a Store<()>) -> (out: Publication<'a>)
        ensures out.begin == self.begin, out.slot == &store.first, out.value == store.first.word,
    /* PUBLICATION */

    fn add(&self, current: Option<usize>, due: Instant) -> (out: (Alarm,bool))
        requires self.well_placed(), current is Some ==> current.unwrap() < self.stores.len(),
        ensures ({ let i = index(current, self.stores@.len());
            out.0.store == i && out.0.key == (due, self.stores@[i].waiting.issued)
                && out.1 == self.stores@[i].waiting.is_first
        }),
    /* ADD */

    fn first(&self) -> (out: Option<Instant>)
        requires self.representable(),
        ensures scan(self, out),
    /* FIRST */

    fn take_due_cut(&self, index: usize, clock: Instant, wakers: &mut Vec<(usize, Instant)>) -> (visited: bool)
        requires self.well_placed(), index < self.stores.len(),
        ensures visited == (self.stores@[index as int].sample() != NEVER
                    && self.stores@[index as int].sample() <= offset(self.begin, clock)),
            final(wakers)@ == if visited { old(wakers)@.push((index,clock)) } else { old(wakers)@ },
    {
        let store = &self.stores[index];
        /* TAKE_DUE */
        true
    }
}

spec fn scan(t: &Timers, out: Option<Instant>) -> bool {
    &&& forall|j: int| 0 <= j < t.stores.len() && #[trigger] t.stores@[j].sample() < u64::MAX ==>
            out.is_some() && out.unwrap() <= t.begin + t.stores@[j].sample()
    &&& out.is_some() ==> exists|j: int| 0 <= j < t.stores.len() && #[trigger] t.stores@[j].sample() < u64::MAX
            && out.unwrap() == t.begin + t.stores@[j].sample()
}

trait SampleRole {
    spec fn value(&self) -> usize;
    fn load(&self, _: Order) -> (out: usize) ensures out == self.value();
}
impl SampleRole for usize {
    spec fn value(&self) -> usize { *self }
    fn load(&self, _: Order) -> usize { *self }
}
struct Marks { role: usize }
impl Marks {
    fn waiter(&self) -> (out: usize) ensures out == self.role,
    /* ROLE_WORD */
}
struct Duty { marks: Marks }
impl Duty {
    fn waiter(&self) -> (out: Option<usize>)
        ensures out == if self.marks.role == 0 { None } else { Some((self.marks.role - 1) as usize) },
    /* WAITER */
}

// Exclusive stand-in for the native alarm guard. Calling `first` here observes
// the driver's own timers, not a cached minimum taken before the guard.
struct AlarmLock { target: Option<Instant> }
impl AlarmLock {
    fn update(&mut self, first: &Timers, now: Instant)
        requires first.representable(),
        ensures forall|i: int| 0 <= i < first.stores.len() && #[trigger] first.stores@[i].sample() < u64::MAX
            ==> final(self).target.is_some() && final(self).target.unwrap() <= first.begin + first.stores@[i].sample(),
    /* RECHECK */
}
struct Queue { timer: Option<()>, alarm: AlarmLock, notifications: usize }
impl Queue {
    fn notify(&mut self)
        requires old(self).notifications < usize::MAX,
        ensures final(self).notifications == old(self).notifications + 1,
            final(self).timer == old(self).timer, final(self).alarm == old(self).alarm,
    { self.notifications += 1; }
    fn set_alarm(&mut self, first: &Timers, now: Instant) -> (armed: bool)
        requires first.representable(),
        ensures armed == old(self).timer.is_some(), final(self).notifications == old(self).notifications,
            !armed ==> *final(self) == *old(self),
            armed ==> forall|i: int| 0 <= i < first.stores.len() && #[trigger] first.stores@[i].sample() < u64::MAX
                ==> final(self).alarm.target.is_some()
                && final(self).alarm.target.unwrap() <= first.begin + first.stores@[i].sample(),
    /* SET_ALARM */
}
fn kqueue_set_alarm(_first: &Timers) -> (out: bool) ensures !out,
/* KQUEUE */

struct Driver { timers: Timers, duty: Duty, queue: Queue, bells: Vec<()>,
                notified: Option<usize>, attended: Option<usize> }
impl Driver {
    fn unpark(&mut self, worker: usize)
        ensures final(self).notified == Some(worker), final(self).attended == old(self).attended,
            final(self).queue == old(self).queue, final(self).timers == old(self).timers,
    { self.notified = Some(worker); }
    fn attend(&mut self, by: Option<usize>)
        ensures final(self).notified == old(self).notified, final(self).attended == by,
            final(self).queue == old(self).queue, final(self).timers == old(self).timers,
    { self.attended = by; }

    fn alarm_after_add(&mut self, current: Option<usize>, due: Instant, alarm: Alarm, first: bool,
                       by: Option<usize>, now: Instant) -> (out: Alarm)
        requires old(self).timers.representable(), old(self).queue.notifications < usize::MAX,
        ensures out == alarm, final(self).timers == old(self).timers,
            ({ let has_waiter = old(self).duty.marks.role > 0;
                let waiter = (old(self).duty.marks.role - 1) as usize;
                let route = first && has_waiter && current != Some(waiter) && old(self).bells.len() > 0;
                &&& final(self).queue.notifications == old(self).queue.notifications
                    + if old(self).bells.len() == 0 && first && current.is_none() { 1int } else { 0 }
                &&& final(self).notified == if route && old(self).queue.timer.is_none()
                    { Some(waiter) } else { old(self).notified }
                &&& route && old(self).queue.timer.is_some() ==> forall|i: int| 0 <= i < old(self).timers.stores.len()
                    && #[trigger] old(self).timers.stores@[i].sample() < u64::MAX
                    ==> final(self).queue.alarm.target.is_some() && final(self).queue.alarm.target.unwrap()
                        <= old(self).timers.begin + old(self).timers.stores@[i].sample()
            }),
    /* DRIVER */
}
}
