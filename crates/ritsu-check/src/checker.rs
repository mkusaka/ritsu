//! Can the recorded operations be explained by some order of single steps?
//!
//! The search follows Wing and Gong with the cache of Lowe: choose an event that
//! no unexplained event precedes, apply it to the abstract state and go on.
//! A pair of explained events and state is visited once.
//!
//! An asynchronous operation is not one event but a short chain of them: it joins
//! its line, may lose a unit, takes effect or leaves. Each has a point inside
//! its own interval.
use crate::{Change, Dropped, End, History, Interval, Kept, Line, Rule, Spec};
use std::{
    collections::HashSet,
    fmt::{self, Debug},
};

/// Search steps after which a history counts as too wide to check.
pub const SEARCH_LIMIT: usize = 2_000_000;

/// Why no order explains a history.
#[derive(Clone, Debug)]
pub struct Violation(String);

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    // The first pending poll.
    Join,
    // The same within a poll that returned ready, where nobody can see it.
    MayJoin,
    // A wake was used up without a unit.
    Lose,
    // The value that the caller saw.
    Return,
    // Dropped or unfinished. Nothing is known about an effect.
    Perhaps,
    // The place in the line is given up.
    Leave,
}

#[derive(Clone, Copy, Debug)]
struct Event {
    record: usize,
    kind: Kind,
    at: Interval,
    after: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct World<S> {
    spec: S,
    // Waiting operations with their line, in the order in which they joined.
    waiting: Vec<Waiting>,
}

impl<S> World<S> {
    // Units that belong to operations further ahead, and whether the rest is enough.
    fn entitled(&self, line: Option<Line>, place: Option<usize>) -> (usize, bool) {
        let Some(line) = line else {
            return (0, true);
        };
        let claimed = self.waiting[..place.unwrap_or(self.waiting.len())]
            .iter()
            .filter(|w| w.line == line.id && (w.overdue || line.rule != Rule::OvertakenOnce))
            .map(|w| w.needs)
            .sum();
        let enough = line.units >= line.needs.saturating_add(claimed);
        (
            claimed,
            enough && (claimed == 0 || line.rule != Rule::FifoAlone),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Waiting {
    record: usize,
    line: u8,
    needs: usize,
    overdue: bool,
}

/// Explain a history from an initial state.
///
/// # Errors
/// Describes the longest explained prefix if no order explains all of it.
///
/// # Panics
/// Panics if the search exceeds [`SEARCH_LIMIT`], because then nothing is known.
pub fn check<S: Spec>(initial: &S, history: &History<S::Op, S::Ret>) -> Result<(), Violation> {
    let events = events(initial, history);
    let mut search = Search {
        history,
        events: &events,
        seen: HashSet::new(),
        order: Vec::new(),
        longest: Vec::new(),
        reason: String::from("no first event is possible"),
        steps: 0,
    };
    let world = World {
        spec: initial.clone(),
        waiting: Vec::new(),
    };
    if search.explain(vec![0; events.len().div_ceil(64)], world) {
        return Ok(());
    }
    let mut text = format!("no order of single steps explains this history of {initial:?}\n");
    text += &history.to_string();
    text += "longest explained order:";
    for &event in &search.longest {
        let Event { record, kind, .. } = events[event];
        text += &format!(" #{record} {kind:?},").to_lowercase();
    }
    text += &format!("\nthen {}", search.reason);
    Err(Violation(text))
}

fn events<S: Spec>(initial: &S, history: &History<S::Op, S::Ret>) -> Vec<Event> {
    let mut events: Vec<Event> = Vec::new();
    // The last event of each operation, or what came before it if it has none.
    let mut last: Vec<Option<usize>> = Vec::new();
    for (record, call) in history.records.iter().enumerate() {
        // The clock orders all others.
        let mut after = history.previous(record).and_then(|previous| last[previous]);
        let mut add = |kind, at| {
            events.push(Event {
                record,
                kind,
                at,
                after,
            });
            after = Some(events.len() - 1);
        };
        // Whether a type has lines at all does not depend on its state.
        let line = initial.line(&call.op);
        let queues = line.is_some_and(|line| line.rule != Rule::OvertakenOnce)
            && initial.set_aside(&call.op).is_none();
        if let (true, [], End::Ready(at, _)) = (queues, &call.pending[..], &call.end) {
            // It can queue and be served within one poll, and others who come in
            // between are behind it.
            add(Kind::MayJoin, *at);
        }
        if let (Some(line), Some((first, later))) = (line, call.pending.split_first()) {
            add(Kind::Join, first.at);
            if line.rule == Rule::OvertakenOnce {
                for poll in later.iter().filter(|poll| poll.woken) {
                    add(Kind::Lose, poll.at);
                }
            }
        }
        let since = |at: Interval| Interval {
            start: call.start,
            ..at
        };
        match &call.end {
            // With this rule the unit is taken in the poll and not before.
            End::Ready(at, _) if line.is_some_and(|l| l.rule == Rule::OvertakenOnce) => {
                add(Kind::Return, *at);
            }
            End::Ready(at, _) => add(Kind::Return, since(*at)),
            End::Dropped(at) => {
                if initial.dropped(&call.op) == Dropped::EitherWay {
                    add(Kind::Perhaps, since(*at));
                }
                if line.is_some() {
                    add(Kind::Leave, *at);
                }
            }
            End::Open => {
                let end = u64::MAX;
                add(Kind::Perhaps, since(Interval { start: 0, end }));
            }
            End::Stuck | End::Kept => {}
        }
        last.push(after);
    }
    events
}

struct Search<'a, S: Spec> {
    history: &'a History<S::Op, S::Ret>,
    events: &'a [Event],
    seen: HashSet<(Vec<u64>, World<S>)>,
    order: Vec<usize>,
    longest: Vec<usize>,
    reason: String,
    steps: usize,
}

fn contains(done: &[u64], event: usize) -> bool {
    done[event / 64] & (1 << (event % 64)) != 0
}

impl<S: Spec> Search<'_, S> {
    fn explain(&mut self, done: Vec<u64>, world: World<S>) -> bool {
        self.steps += 1;
        assert!(
            self.steps <= SEARCH_LIMIT,
            "history too wide to check, use fewer overlapping operations\n{}",
            self.history
        );
        let open = || (0..self.events.len()).filter(|&event| !contains(&done, event));
        // Nothing that started after this point can come next.
        let Some(deadline) = open().map(|event| self.events[event].at.end).min() else {
            return self.finished(&world);
        };
        let mut next: Vec<usize> = open()
            .filter(|&event| self.events[event].at.start < deadline)
            .filter(|&event| self.events[event].after.is_none_or(|e| contains(&done, e)))
            .collect();
        next.sort_by_key(|&event| self.events[event].at.end);
        for event in next {
            let mut outcomes = Vec::new();
            let refused = self.apply(&world, event, &mut outcomes);
            if let Some(refused) = refused.filter(|_| self.order.len() >= self.longest.len()) {
                self.longest.clone_from(&self.order);
                self.reason = refused;
            }
            for outcome in outcomes {
                let mut done = done.clone();
                done[event / 64] |= 1 << (event % 64);
                if self.seen.insert((done.clone(), outcome.clone())) {
                    self.order.push(event);
                    if self.explain(done, outcome) {
                        return true;
                    }
                    self.order.pop();
                }
            }
        }
        false
    }

    // The world without the calls that were woken and only kept. Each bit of `took` tells
    // whether one of them has taken its share before, as far as its type may hold one.
    fn without_kept(&self, world: &World<S>, took: u32) -> World<S> {
        let mut world = world.clone();
        let records = self.history.records.iter().enumerate();
        let kept = records.filter(|(_, record)| record.end == End::Kept);
        for (bit, (id, record)) in kept.enumerate() {
            let line = world.spec.line(&record.op);
            let place = world.waiting.iter().position(|w| w.record == id);
            let mut change = Change::Left;
            if took >> bit & 1 == 1 && world.spec.kept(&record.op) == Kept::HoldsItsShare {
                let (_, entitled) = world.entitled(line, place);
                if entitled && world.spec.step(&record.op).is_some() {
                    change = Change::Served;
                }
            }
            if let Some(place) = place {
                world.waiting.remove(place);
                let calls = world.waiting.len();
                world.spec.waiting(change, &record.op, calls);
            }
        }
        world
    }

    // What a call that waits at the end could return.
    fn could_return(world: &World<S>, record: usize, op: &S::Op) -> Option<S::Ret> {
        let place = world.waiting.iter().position(|w| w.record == record);
        // Waiting behind an operation that waits itself is no fault.
        let (_, entitled) = world.entitled(world.spec.line(op), place);
        entitled.then(|| world.spec.clone().step(op)).flatten()
    }

    fn finished(&mut self, world: &World<S>) -> bool {
        let records = &self.history.records;
        let line = |op| world.spec.line(op).map(|line| line.id);
        let kept = records.iter().filter(|record| record.end == End::Kept);
        let held = kept
            .clone()
            .filter(|record| world.spec.kept(&record.op) == Kept::HoldsAll);
        let held: Vec<_> = held.map(|record| line(&record.op)).collect();
        // Which of the kept calls would take their share is not known. So it is a fault only if
        // the others could go on in every case.
        let cases = 0..1u32 << kept.clone().count();
        let worlds: Vec<_> = cases.map(|took| self.without_kept(world, took)).collect();
        for (id, record) in records.iter().enumerate() {
            if record.end != End::Stuck || held.contains(&line(&record.op)) {
                continue;
            }
            let mut results =
                (worlds.iter()).map(|world| Self::could_return(world, id, &record.op));
            if let (Some(Some(ret)), true) = (results.next(), results.all(|ret| ret.is_some())) {
                let kept = if kept.clone().next().is_some() {
                    ", whatever the calls take that are only kept"
                } else {
                    ""
                };
                self.reason = format!(
                    "#{id} {:?} waits forever, although it could return {ret:?} from {:?}{kept}",
                    record.op, worlds[0].spec
                );
                self.longest.clone_from(&self.order);
                return false;
            }
        }
        true
    }

    // Add every state that can follow, or say why there is none.
    fn apply(&self, world: &World<S>, event: usize, out: &mut Vec<World<S>>) -> Option<String> {
        let Event { record, kind, .. } = self.events[event];
        let call = &self.history.records[record];
        let mut world = world.clone();
        let line = world.spec.line(&call.op);
        let place = world.waiting.iter().position(|w| w.record == record);
        let (claimed, entitled) = world.entitled(line, place);
        match kind {
            Kind::Join | Kind::MayJoin => {
                if matches!(kind, Kind::MayJoin) {
                    out.push(world.clone());
                }
                let line = line.expect("only lines are joined");
                world.waiting.push(Waiting {
                    record,
                    line: line.id,
                    needs: line.needs,
                    overdue: false,
                });
                if !world
                    .spec
                    .waiting(Change::Joined, &call.op, world.waiting.len())
                {
                    if matches!(kind, Kind::MayJoin) {
                        return None;
                    }
                    return Some(format!(
                        "#{record} {:?} waited, although {:?} had something for it",
                        call.op, world.spec
                    ));
                }
            }
            Kind::Lose => {
                if entitled {
                    return Some(format!(
                        "#{record} {:?} was woken and stayed pending, although a unit was free \
                         for it in {:?}",
                        call.op, world.spec
                    ));
                }
                world.waiting[place.expect("joined")].overdue = true;
            }
            Kind::Return => {
                let End::Ready(_, seen) = &call.end else {
                    unreachable!("only a ready operation returns")
                };
                let before = world.spec.clone();
                let expected = if claimed > 0 && !entitled {
                    // A call that does not wait sees reserved units as absent.
                    let refusal = world.spec.set_aside(&call.op);
                    if refusal.is_none() {
                        return Some(format!(
                            "#{record} {:?} returned {seen:?} and passed {claimed} earlier \
                             operations that {before:?} has to serve first",
                            call.op
                        ));
                    }
                    refusal
                } else {
                    world.spec.resolve(&call.op, seen)
                };
                if expected.as_ref() != Some(seen) {
                    let instead = match expected {
                        Some(ret) => format!("{ret:?}"),
                        None => String::from("waiting"),
                    };
                    return Some(format!(
                        "#{record} {:?} returned {seen:?} instead of {instead} from {before:?} \
                         with {claimed} units set aside",
                        call.op
                    ));
                }
                if let Some(place) = place {
                    world.waiting.remove(place);
                    if !world
                        .spec
                        .waiting(Change::Served, &call.op, world.waiting.len())
                    {
                        return Some(format!("#{record} {:?} cannot be over", call.op));
                    }
                }
            }
            Kind::Perhaps => {
                out.push(world.clone());
                if entitled && world.spec.step(&call.op).is_none() {
                    return None;
                }
            }
            Kind::Leave => {
                if let Some(place) = place {
                    world.waiting.remove(place);
                    if !world
                        .spec
                        .waiting(Change::Left, &call.op, world.waiting.len())
                    {
                        return Some(format!("#{record} {:?} cannot be over", call.op));
                    }
                }
            }
        }
        out.push(world);
        None
    }
}
