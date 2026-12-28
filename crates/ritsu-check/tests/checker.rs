//! The checker against histories with a known answer and against brute force.
use ritsu_check::{
    check, Dropped, End, History, Interval, Kept, Line, Poll, Record, Rng, Rule, Spec,
};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Op {
    Send(u8),
    TrySend(u8),
    Recv,
    TryRecv,
    Close,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Ret {
    Done,
    Got(u8),
    Nothing,
    Closed,
}
use {Op::*, Ret::*};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Queue {
    values: VecDeque<u8>,
    limit: usize,
    closed: bool,
    dropped: Dropped,
    kept: Kept,
    rule: Option<Rule>,
}
fn queue(limit: usize) -> Queue {
    Queue {
        values: VecDeque::new(),
        limit,
        closed: false,
        dropped: Dropped::NoEffect,
        kept: Kept::HoldsNobody,
        rule: None,
    }
}

impl Spec for Queue {
    type Op = Op;
    type Ret = Ret;
    fn step(&mut self, op: &Op) -> Option<Ret> {
        match op {
            Send(_) | TrySend(_) if self.closed => Some(Closed),
            Send(v) | TrySend(v) if self.values.len() < self.limit => {
                self.values.push_back(*v);
                Some(Done)
            }
            Send(_) => None,
            TrySend(_) => Some(Nothing),
            Recv | TryRecv => match self.values.pop_front() {
                Some(value) => Some(Got(value)),
                None if self.closed => Some(Closed),
                None => (*op == TryRecv).then_some(Nothing),
            },
            Close => {
                self.closed = true;
                Some(Done)
            }
        }
    }
    fn dropped(&self, _: &Op) -> Dropped {
        self.dropped
    }
    fn kept(&self, _: &Op) -> Kept {
        self.kept
    }
    fn line(&self, op: &Op) -> Option<Line> {
        let rule = self.rule?;
        let (id, units) = match op {
            Send(_) | TrySend(_) => (0, self.limit - self.values.len()),
            Recv | TryRecv => (1, self.values.len()),
            Close => return None,
        };
        let units = if self.closed { usize::MAX } else { units };
        Some(Line {
            id,
            units,
            needs: 1,
            rule,
        })
    }
    fn set_aside(&self, op: &Op) -> Option<Ret> {
        matches!(op, TrySend(_) | TryRecv).then_some(Nothing)
    }
}

fn at(start: u64, end: u64) -> Interval {
    Interval { start, end }
}
fn ready(op: Op, start: u64, end: u64, ret: Ret) -> Record<Op, Ret> {
    Record {
        op,
        start,
        pending: vec![],
        end: End::Ready(at(start, end), ret),
    }
}
// Polls that returned pending as (start, end, woken).
fn waited(op: Op, polls: &[(u64, u64, bool)], end: End<Ret>) -> Record<Op, Ret> {
    Record {
        op,
        start: polls[0].0,
        pending: polls
            .iter()
            .map(|&(start, end, woken)| Poll {
                at: at(start, end),
                woken,
            })
            .collect(),
        end,
    }
}
fn verdict(spec: &Queue, records: Vec<Record<Op, Ret>>) -> Result<(), String> {
    let mut history = History::default();
    history.records = records;
    check(spec, &history).map_err(|violation| violation.to_string())
}
#[track_caller]
fn good(spec: &Queue, records: Vec<Record<Op, Ret>>) {
    verdict(spec, records).unwrap();
}
#[track_caller]
fn bad(spec: &Queue, records: Vec<Record<Op, Ret>>, reason: &str) {
    let text = verdict(spec, records).unwrap_err();
    assert!(text.contains(reason), "unexpected reason: {text}");
}

#[test]
fn overlap_allows_either_order_and_real_time_does_not() {
    let q = queue(4);
    // Both sends overlap, so the second value can come out first.
    good(
        &q,
        vec![
            ready(Send(1), 1, 4, Done),
            ready(Send(2), 2, 3, Done),
            ready(TryRecv, 5, 6, Got(2)),
        ],
    );
    bad(
        &q,
        vec![
            ready(Send(1), 1, 2, Done),
            ready(Send(2), 3, 4, Done),
            ready(TryRecv, 5, 6, Got(2)),
        ],
        "returned Got(2) instead of Got(1)",
    );
    // A value cannot arrive twice or before it was sent.
    bad(
        &q,
        vec![
            ready(Send(1), 1, 2, Done),
            ready(TryRecv, 3, 6, Got(1)),
            ready(TryRecv, 4, 5, Got(1)),
        ],
        "returned Got(1) instead of",
    );
    bad(
        &q,
        vec![ready(TryRecv, 1, 2, Got(1)), ready(Send(1), 3, 4, Done)],
        "returned Got(1) instead of Nothing",
    );
}

#[test]
fn a_dropped_operation_follows_its_promise() {
    let dropped = |start, end| End::Dropped(at(start, end));
    // The value of the dropped send arrives.
    let history = || {
        vec![
            ready(Send(1), 1, 2, Done),
            waited(Send(2), &[(3, 4, false)], dropped(7, 8)),
            ready(TryRecv, 5, 6, Got(1)),
            ready(TryRecv, 9, 10, Got(2)),
        ]
    };
    let mut q = queue(1);
    bad(&q, history(), "returned Got(2) instead of Nothing");
    q.dropped = Dropped::EitherWay;
    good(&q, history());
    // Not taking effect is fine as well, but not a late effect.
    let mut late = history();
    late[3] = ready(TryRecv, 9, 10, Nothing);
    late.push(ready(TryRecv, 11, 12, Got(2)));
    bad(&q, late, "returned Got(2) instead of Nothing");
}

#[test]
fn an_unfinished_operation_may_have_taken_effect() {
    let mut q = queue(1);
    q.dropped = Dropped::NoEffect;
    let open = || Record {
        op: Send(1),
        start: 1,
        pending: vec![],
        end: End::Open,
    };
    good(&q, vec![open(), ready(TryRecv, 2, 3, Got(1))]);
    good(&q, vec![open(), ready(TryRecv, 2, 3, Nothing)]);
}

#[test]
fn a_lost_wake_is_an_operation_that_could_finish() {
    let q = queue(1);
    let stuck = |op, start| waited(op, &[(start, start + 1, false)], End::Stuck);
    good(&q, vec![stuck(Recv, 1)]);
    good(&q, vec![ready(Send(1), 1, 2, Done), stuck(Send(2), 3)]);
    bad(
        &q,
        vec![stuck(Recv, 1), ready(Send(1), 3, 4, Done)],
        "waits forever",
    );
    bad(
        &q,
        vec![stuck(Recv, 1), ready(Close, 3, 4, Done)],
        "waits forever",
    );
    // One value cannot serve two receivers.
    good(
        &q,
        vec![
            waited(Recv, &[(1, 2, false)], End::Ready(at(7, 8), Got(1))),
            stuck(Recv, 3),
            ready(Send(1), 5, 6, Done),
        ],
    );
}

#[test]
fn a_waiting_operation_is_passed_once_at_most() {
    let mut q = queue(2);
    let first = [(1, 2, false), (7, 8, true)];
    let history = |last: Record<Op, Ret>| {
        vec![
            waited(Recv, &first, End::Stuck),
            ready(Send(1), 3, 4, Done),
            ready(TryRecv, 5, 6, Got(1)),
            ready(Send(2), 9, 10, Done),
            last,
        ]
    };
    // The unit of 2 belongs to the first receiver, so nobody else sees it.
    let served = |last| {
        let mut history = history(last);
        history[0] = waited(Recv, &first, End::Ready(at(13, 14), Got(2)));
        history
    };
    for rule in [None, Some(Rule::OvertakenOnce)] {
        q.rule = rule;
        let taken = verdict(&q, history(ready(TryRecv, 11, 12, Got(2))));
        assert_eq!(taken.is_ok(), rule.is_none());
        let refused = verdict(&q, served(ready(TryRecv, 11, 12, Nothing)));
        // Without a line the first receiver can have taken the value before.
        assert!(refused.is_ok());
    }
    // Strict order does not even allow the first theft.
    q.rule = Some(Rule::Fifo);
    let stolen = vec![
        waited(Recv, &[(1, 2, false)], End::Ready(at(9, 10), Got(2))),
        ready(Send(1), 3, 4, Done),
        ready(Recv, 5, 6, Got(1)),
        ready(Send(2), 7, 8, Done),
    ];
    bad(&q, stolen.clone(), "instead of Got(1)");
    q.rule = Some(Rule::OvertakenOnce);
    good(&q, stolen);
}

#[test]
fn a_wake_without_a_unit_needs_a_thief() {
    let mut q = queue(2);
    q.rule = Some(Rule::OvertakenOnce);
    let polls = [(1, 2, false), (5, 6, true)];
    let history = |woken| {
        let mut polls = polls;
        polls[1].2 = woken;
        vec![
            waited(Recv, &polls, End::Ready(at(7, 8), Got(1))),
            ready(Send(1), 3, 4, Done),
        ]
    };
    bad(&q, history(true), "was woken and stayed pending");
    good(&q, history(false));
}

// Everything below decides the same question by listing all orders, without a
// cache and without the rule for the next candidate.

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Join,
    Lose,
    Return,
    Effect,
    Leave,
}
type Point = (usize, Act, u64, u64);

// Every selection of effects that the unknown ends allow.
fn choices(spec: &Queue, records: &[Record<Op, Ret>]) -> Vec<Vec<Point>> {
    let mut all = vec![vec![]];
    for (id, call) in records.iter().enumerate() {
        let mut points = vec![];
        let lined = spec.rule.is_some() && call.op != Close;
        for (n, poll) in call.pending.iter().enumerate() {
            if lined && n == 0 {
                points.push((id, Act::Join, poll.at.start, poll.at.end));
            } else if spec.rule == Some(Rule::OvertakenOnce) && lined && poll.woken {
                points.push((id, Act::Lose, poll.at.start, poll.at.end));
            }
        }
        let mut effect = None;
        match &call.end {
            End::Ready(at, _) => {
                let waits = matches!(call.op, Send(_) | Recv);
                if waits && spec.rule == Some(Rule::Fifo) && call.pending.is_empty() {
                    points.push((id, Act::Join, at.start, at.end));
                }
                let late = spec.rule == Some(Rule::OvertakenOnce) && lined;
                let start = if late { at.start } else { call.start };
                points.push((id, Act::Return, start, at.end));
            }
            End::Dropped(at) => {
                if spec.dropped == Dropped::EitherWay {
                    effect = Some((points.len(), (id, Act::Effect, call.start, at.end)));
                }
                if lined {
                    points.push((id, Act::Leave, at.start, at.end));
                }
            }
            End::Open => {
                effect = Some((points.len(), (id, Act::Effect, call.start, u64::MAX)));
            }
            End::Stuck | End::Kept => {}
        }
        let mut next = vec![];
        for prefix in &all {
            next.push([prefix.as_slice(), &points].concat());
            if let Some((place, point)) = effect {
                let mut points = points.clone();
                points.insert(place, point);
                next.push([prefix.as_slice(), &points].concat());
            }
        }
        all = next;
    }
    all
}

fn permutations(rest: &mut Vec<Point>, order: &mut Vec<Point>, test: &mut dyn FnMut(&[Point])) {
    if rest.is_empty() {
        return test(order);
    }
    for index in 0..rest.len() {
        let point = rest.remove(index);
        order.push(point);
        permutations(rest, order, test);
        order.pop();
        rest.insert(index, point);
    }
}

fn explains(spec: &Queue, records: &[Record<Op, Ret>], order: &[Point], chosen: &[Point]) -> bool {
    // Real time, and the order within one operation.
    for (n, a) in order.iter().enumerate() {
        for b in &order[n + 1..] {
            let place = |p| chosen.iter().position(|q| q == p);
            if b.3 < a.2 || (a.0 == b.0 && place(a) > place(b)) {
                return false;
            }
        }
    }
    let mut spec = spec.clone();
    let mut line: Vec<(usize, bool)> = vec![];
    for &(id, act, ..) in order {
        let op = records[id].op;
        let sends = |op| matches!(op, Send(_) | TrySend(_));
        let lined = spec.rule.is_some() && op != Close;
        let units = match (spec.closed, sends(op)) {
            (true, _) => 99,
            (_, true) => spec.limit - spec.values.len(),
            (_, false) => spec.values.len(),
        };
        let ahead = line
            .iter()
            .take_while(|(other, _)| *other != id)
            .filter(|(other, _)| sends(records[*other].op) == sends(op))
            .filter(|(_, overdue)| *overdue || spec.rule == Some(Rule::Fifo))
            .count();
        let blocked = lined && units <= ahead;
        match act {
            Act::Join => line.push((id, false)),
            Act::Lose => {
                if !blocked {
                    return false;
                }
                line.iter_mut().find(|w| w.0 == id).unwrap().1 = true;
            }
            Act::Leave => line.retain(|w| w.0 != id),
            Act::Effect => {
                if blocked || spec.step(&op).is_none() {
                    return false;
                }
            }
            Act::Return => {
                let End::Ready(_, seen) = records[id].end else {
                    unreachable!()
                };
                let expected = match op {
                    Send(_) | Recv if blocked => None,
                    TrySend(_) | TryRecv if blocked => Some(Nothing),
                    _ => spec.step(&op),
                };
                if expected != Some(seen) {
                    return false;
                }
                line.retain(|w| w.0 != id);
            }
        }
    }
    records.iter().enumerate().all(|(id, call)| {
        let sends = |op| matches!(op, Send(_) | TrySend(_));
        let units = match (spec.closed, sends(call.op)) {
            (true, _) => 99,
            (_, true) => spec.limit - spec.values.len(),
            (_, false) => spec.values.len(),
        };
        let ahead = line
            .iter()
            .take_while(|(other, _)| *other != id)
            .filter(|(other, _)| sends(records[*other].op) == sends(call.op))
            .filter(|(_, overdue)| *overdue || spec.rule == Some(Rule::Fifo))
            .count();
        let behind = spec.rule.is_some() && units <= ahead;
        call.end != End::Stuck || behind || spec.clone().step(&call.op).is_none()
    })
}

fn brute_force(spec: &Queue, records: &[Record<Op, Ret>]) -> Option<bool> {
    let choices = choices(spec, records);
    if choices.iter().any(|points| points.len() > 7) {
        return None;
    }
    Some(choices.into_iter().any(|chosen| {
        let mut found = false;
        permutations(&mut chosen.clone(), &mut vec![], &mut |order| {
            found |= explains(spec, records, order, &chosen);
        });
        found
    }))
}

// Random clients that act on a plain queue at one moment inside each poll, so
// that many histories are explainable. Some answers are then changed.
fn random_history(rng: &mut Rng, spec: &Queue) -> Vec<Record<Op, Ret>> {
    let count = 2 + rng.below(4);
    let mut free = 0;
    let mut times = vec![];
    // Give every operation a few ordered readings, mixed with the others.
    for id in 0..count {
        let polls = 1 + rng.below(3);
        for _ in 0..2 * polls {
            times.push((free + rng.below(9), rng.bits(), id));
        }
        free += rng.below(5);
    }
    times.sort_unstable();
    let mut state = spec.clone();
    (0..count)
        .map(|id| {
            let mut own = times.iter().enumerate().filter(|(_, t)| t.2 == id);
            let mut reading = || own.next().map(|(n, _)| n as u64 + 1);
            let op = match rng.below(9) {
                0 | 1 => Send(id as u8),
                2 => TrySend(id as u8),
                3..=5 => Recv,
                6 | 7 => TryRecv,
                _ => Close,
            };
            let mut polls = vec![];
            while let Some(start) = reading() {
                polls.push((start, reading().unwrap(), rng.chance(50)));
            }
            let waits = matches!(op, Send(_) | Recv);
            if !waits {
                polls.truncate(1);
            }
            let (start, end, _) = polls[polls.len() - 1];
            let start_of_all = polls[0].0;
            let answer = state.step(&op).unwrap_or(Nothing);
            let answer = if rng.chance(15) {
                [Done, Got(rng.below(count) as u8), Nothing, Closed][rng.below(4)]
            } else {
                answer
            };
            let mut last = End::Ready(at(start, end), answer);
            if waits && polls.len() == 1 && rng.chance(20) {
                last = End::Open;
            }
            if waits && polls.len() > 1 {
                match rng.below(5) {
                    0 => last = End::Dropped(at(start, end)),
                    1 => last = End::Stuck,
                    2 => last = End::Open,
                    _ => {}
                }
            }
            polls.pop();
            let mut record = Record {
                op,
                start: start_of_all,
                pending: vec![],
                end: last,
            };
            for (start, end, woken) in polls {
                record.pending.push(Poll {
                    at: at(start, end),
                    woken,
                });
            }
            record
        })
        .collect()
}

#[test]
fn agrees_with_brute_force() {
    let (mut yes, mut no) = ([0; 3], [0; 3]);
    let seeds = if cfg!(miri) { 100 } else { 10_000 };
    for seed in 0..seeds {
        let mut rng = Rng::new(seed);
        let mut spec = queue(1 + rng.below(2));
        let rule = rng.below(3);
        spec.rule = [None, Some(Rule::Fifo), Some(Rule::OvertakenOnce)][rule];
        spec.dropped = [Dropped::EitherWay, Dropped::NoEffect][rng.below(2)];
        let records = random_history(&mut rng, &spec);
        let Some(expected) = brute_force(&spec, &records) else {
            continue;
        };
        let found = verdict(&spec, records);
        assert_eq!(found.is_ok(), expected, "seed {seed}: {found:?} {spec:?}");
        if expected {
            yes[rule] += 1;
        } else {
            no[rule] += 1;
        }
    }
    println!("explained {yes:?}, rejected {no:?}");
    // Neither answer may be rare, or the comparison shows little.
    if !cfg!(miri) {
        assert!(yes.iter().chain(&no).all(|&n| n > 150), "{yes:?} {no:?}");
    }
}

/// A flag that is read with one atomic load.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Flag(bool);
impl Spec for Flag {
    type Op = bool;
    type Ret = bool;
    // True raises the flag, false reads it.
    fn step(&mut self, raise: &bool) -> Option<bool> {
        self.0 |= raise;
        Some(self.0)
    }
}

/// Calls one after the other, as (thread, raise, seen). Reads can miss news.
fn explained(calls: &[(usize, bool, bool)]) -> bool {
    let mut history = History::default();
    let mut previous = [None; 2];
    for &(thread, raise, seen) in calls {
        let id = history.begin(raise);
        let start = history.start(id);
        if !raise {
            history.stale(id, previous[thread]);
        }
        history.ready(id, start, seen);
        previous[thread] = Some(id);
    }
    check(&Flag(false), &history).is_ok()
}

#[test]
fn a_thread_can_miss_the_news_of_another_but_not_its_own() {
    let raise = |thread| (thread, true, true);
    let read = |thread, seen| (thread, false, seen);
    // Twice as well, because nothing orders the threads.
    assert!(explained(&[raise(0), read(1, false), read(1, false)]));
    assert!(explained(&[raise(0), read(1, false), read(1, true)]));
    // Never back, and never behind an own call.
    assert!(!explained(&[raise(0), read(1, true), read(1, false)]));
    assert!(!explained(&[raise(0), read(0, false)]));
    assert!(!explained(&[raise(0), read(0, true), read(0, false)]));
    assert!(!explained(&[raise(0), raise(1), read(1, false)]));
    // Nor news that did not happen.
    assert!(!explained(&[read(1, true), raise(0)]));
}

#[test]
fn a_call_that_is_only_kept_holds_up_what_its_type_says() {
    let pending = |op, start, end| waited(op, &[(start, start + 1, false)], end);
    // Two receivers wait, and only the first one is woken. It is kept.
    let history = |values: &[u8]| {
        let mut all = vec![pending(Recv, 1, End::Kept), pending(Recv, 3, End::Stuck)];
        for (&value, start) in values.iter().zip([5, 7]) {
            all.push(ready(Send(value), start, start + 1, Done));
        }
        all
    };
    for rule in [None, Some(Rule::Fifo), Some(Rule::OvertakenOnce)] {
        let q = |kept| Queue {
            kept,
            rule,
            ..queue(2)
        };
        bad(&q(Kept::HoldsNobody), history(&[1]), "waits forever");
        good(&q(Kept::HoldsItsShare), history(&[1]));
        bad(&q(Kept::HoldsItsShare), history(&[1, 2]), "waits forever");
        good(&q(Kept::HoldsAll), history(&[1, 2]));
        // Nothing is there for the other one.
        good(&q(Kept::HoldsNobody), history(&[]));
        // One that was never woken is a lost wake, whatever the type says.
        let lost = vec![pending(Recv, 1, End::Stuck), ready(Send(1), 5, 6, Done)];
        bad(&q(Kept::HoldsAll), lost, "waits forever");
    }
}
