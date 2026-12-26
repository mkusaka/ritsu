//! Future sets, shared futures, stream combinators, supervision and rate
//! limits compared with sequential models, one poll at a time.

use ritsu::{
    future::{shared, FutureSet, Key, OrderedSet, Shared},
    sim,
    stream::{self, Stream},
    supervisor::{supervise, ChildSpec, Failure, Reason, Restart, RestartLimit, Supervisor},
    sync::CancellationToken,
    time::{Backoff, Limited, RateLimiter},
};
use ritsu_stress::harness::{inject, quietly, Injected};
use ritsu_stress::{explore, model, note, Ledger, Probe, Probes, Rng, Slot, Token, World};
use std::{
    any::Any,
    cell::{Cell, RefCell},
    collections::BTreeMap,
    future::{poll_fn, Future},
    num::{NonZeroU32, NonZeroUsize},
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::{Poll, Wake, Waker},
    time::Duration,
};

fn some(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap()
}

/// Turn a panic of a poll into a value.
async fn caught<F: Future>(future: F) -> Result<F::Output, Box<dyn Any + Send>> {
    let mut future = std::pin::pin!(future);
    poll_fn(
        |cx| match catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(cx))) {
            Ok(poll) => poll.map(Ok),
            Err(payload) => Poll::Ready(Err(payload)),
        },
    )
    .await
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fate {
    Wait,
    Finish,
    Panic,
}
/// Controls one child. It also checks that nobody polls it without a reason.
#[derive(Clone)]
struct Remote(Rc<Control>);
struct Control {
    fate: Cell<Fate>,
    waker: RefCell<Option<Waker>>,
    due: Arc<AtomicBool>,
}
/// Notes a wake and passes it on.
struct Due(Arc<AtomicBool>, Waker);
impl Wake for Due {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
        self.1.wake_by_ref();
    }
}
impl Remote {
    fn new() -> Self {
        Self(Rc::new(Control {
            fate: Cell::new(Fate::Wait),
            waker: RefCell::default(),
            due: Arc::new(AtomicBool::new(true)),
        }))
    }
    /// Let the child continue. A wake may come more than once.
    fn set(&self, fate: Fate, wakes: usize) {
        self.0.fate.set(fate);
        self.wake(wakes);
    }
    fn wake(&self, times: usize) {
        let waker = self.0.waker.borrow().clone();
        for _ in 0..times {
            if let Some(waker) = &waker {
                waker.wake_by_ref();
            }
        }
    }
    fn child(&self, value: Token) -> impl Future<Output = Token> {
        let control = self.0.clone();
        let mut value = Some(value);
        poll_fn(move |cx| {
            assert!(
                control.due.swap(false, Ordering::SeqCst),
                "polled without a wake"
            );
            let due = Arc::new(Due(control.due.clone(), cx.waker().clone()));
            // The last registration counts, as for any future.
            *control.waker.borrow_mut() = Some(due.into());
            match control.fate.get() {
                Fate::Wait => Poll::Pending,
                Fate::Panic => inject(),
                Fate::Finish => {
                    control.waker.borrow_mut().take();
                    Poll::Ready(value.take().unwrap())
                }
            }
        })
    }
}
impl Drop for Control {
    fn drop(&mut self) {
        self.waker.take();
    }
}

type Child = Pin<Box<dyn Future<Output = Token>>>;
fn child(ledger: &Ledger) -> (usize, Remote, Child) {
    let (value, remote) = (ledger.token(), Remote::new());
    let id = value.id;
    let future = Box::pin(remote.child(value));
    (id, remote, future)
}

type Caught<T> = Result<T, Box<dyn Any + Send>>;

struct Unordered {
    ledger: Ledger,
    set: Slot<FutureSet<Child>>,
    children: BTreeMap<Key, (usize, Remote)>,
    /// Handles of children that left the set.
    gone: Vec<Remote>,
}
impl World<'static> for Unordered {
    const KEEPS_WAKER: bool = true;
    type Tag = ();
    type Out = Caught<Option<(Key, Token)>>;
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, (), Self::Out>) {
        let keys: Vec<Key> = self.children.keys().copied().collect();
        let pick = (!keys.is_empty()).then(|| keys[rng.below(keys.len())]);
        match rng.below(10) {
            0..=2 => {
                let Some(mut set) = self.set.lend() else {
                    return;
                };
                probes.start((), async move { caught(set.next_with_key()).await });
            }
            3..=5 => {
                let (id, remote, future) = child(&self.ledger);
                let Some(key) = self.set.with(|set| set.push(future)) else {
                    return;
                };
                note(|| format!("push {id}"));
                assert!(keys.last() < Some(&key), "keys must grow");
                self.children.insert(key, (id, remote));
            }
            6 | 7 => {
                let Some(key) = pick else { return };
                let fate = if rng.chance(20) {
                    Fate::Panic
                } else {
                    Fate::Finish
                };
                note(|| format!("{:?} for {}", fate, self.children[&key].0));
                self.children[&key].1.set(fate, rng.range(1, 2));
            }
            8 => {
                let Some(key) = pick else { return };
                let Some(future) = self.set.with(|set| set.remove(key)) else {
                    return;
                };
                let (id, remote) = self.children.remove(&key).unwrap();
                note(|| format!("remove {id}"));
                drop(future.expect("the child is in the set"));
                assert!(self.ledger.dropped(id));
                self.gone.push(remote);
            }
            _ => {
                // Wakes without progress and wakes of children that left.
                if let Some(key) = pick {
                    self.children[&key].1.wake(1);
                }
                self.gone.iter().for_each(|remote| remote.wake(1));
            }
        }
    }
    fn ready(&mut self, (): (), out: Self::Out) {
        match out {
            Ok(None) => assert!(self.children.is_empty(), "ended early"),
            Ok(Some((key, value))) => {
                let (id, remote) = self.children.remove(&key).expect("an unknown key");
                assert_eq!(value.id, id);
                assert_eq!(remote.0.fate.get(), Fate::Finish);
            }
            Err(payload) => {
                assert!(payload.is::<Injected>());
                let set = &self.set;
                // The set removed the child that panicked and kept the others.
                let left = set.with(|set| set.len()).unwrap();
                assert_eq!(left + 1, self.children.len());
                let mut panicked = self.children.iter().filter(|(_, (id, remote))| {
                    remote.0.fate.get() == Fate::Panic && self.ledger.dropped(*id)
                });
                let key = *panicked.next().expect("a child panicked").0;
                assert!(panicked.next().is_none());
                self.children.remove(&key);
            }
        }
    }
    fn check(&mut self, _: &Probes<'static, (), Self::Out>) {
        if let Some(len) = self.set.with(|set| (set.len(), set.is_empty())) {
            assert_eq!(len, (self.children.len(), self.children.is_empty()));
        }
    }
    fn idle(&mut self, probes: &Probes<'static, (), Self::Out>) {
        if !probes.is_empty() {
            assert!(!self.children.is_empty(), "sleeps on an empty set");
            for (id, remote) in self.children.values() {
                assert_eq!(remote.0.fate.get(), Fate::Wait, "child {id} is not served");
            }
        }
    }
}

#[test]
fn future_set_model() {
    model("future_set_model", 120, |rng, steps| {
        let mut world = Unordered {
            ledger: Ledger::new(),
            set: Slot::new(FutureSet::new()),
            children: BTreeMap::new(),
            gone: Vec::new(),
        };
        explore(&mut world, rng, steps);
        let ledger = world.ledger.clone();
        drop(world);
        ledger.verify();
    });
}

struct Ordered {
    ledger: Ledger,
    set: Slot<OrderedSet<Child>>,
    limit: usize,
    /// Oldest first.
    children: Vec<(usize, Remote)>,
}
impl World<'static> for Ordered {
    const KEEPS_WAKER: bool = true;
    type Tag = ();
    type Out = Caught<Option<Token>>;
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, (), Self::Out>) {
        match rng.below(10) {
            0..=2 => {
                let Some(mut set) = self.set.lend() else {
                    return;
                };
                probes.start((), async move { caught(set.next()).await });
            }
            3..=6 => {
                let (id, remote, future) = child(&self.ledger);
                let Some(result) = self.set.with(|set| set.try_push(future)) else {
                    return;
                };
                note(|| format!("push {id}: {}", result.is_ok()));
                assert_eq!(result.is_ok(), self.children.len() < self.limit);
                if result.is_ok() {
                    self.children.push((id, remote));
                } else {
                    assert!(!self.ledger.dropped(id), "the refused future is gone");
                }
            }
            _ => {
                if self.children.is_empty() {
                    return;
                }
                let (id, remote) = &self.children[rng.below(self.children.len())];
                let fate = if rng.chance(10) {
                    Fate::Panic
                } else {
                    Fate::Finish
                };
                if remote.0.fate.get() == Fate::Wait {
                    note(|| format!("{fate:?} for {id}"));
                    remote.set(fate, 1);
                }
            }
        }
    }
    fn ready(&mut self, (): (), out: Self::Out) {
        match out {
            Ok(None) => assert!(self.children.is_empty(), "ended early"),
            Ok(Some(value)) => {
                let (id, _) = self.children.remove(0);
                assert_eq!(value.id, id, "out of order");
            }
            Err(payload) => {
                assert!(payload.is::<Injected>());
                let index = self.children.iter().position(|(id, remote)| {
                    remote.0.fate.get() == Fate::Panic && self.ledger.dropped(*id)
                });
                self.children.remove(index.expect("a child panicked"));
            }
        }
    }
    fn check(&mut self, _: &Probes<'static, (), Self::Out>) {
        let state = |set: &mut OrderedSet<Child>| (set.len(), set.is_empty(), set.is_full());
        if let Some(state) = self.set.with(state) {
            let len = self.children.len();
            assert_eq!(state, (len, len == 0, len == self.limit));
        }
    }
    fn idle(&mut self, probes: &Probes<'static, (), Self::Out>) {
        if !probes.is_empty() {
            let (id, remote) = self.children.first().expect("sleeps on an empty set");
            assert_eq!(remote.0.fate.get(), Fate::Wait, "child {id} is not served");
        }
    }
}

#[test]
fn ordered_set_model() {
    model("ordered_set_model", 120, |rng, steps| {
        let limit = rng.range(1, 5);
        let mut world = Ordered {
            ledger: Ledger::new(),
            set: Slot::new(OrderedSet::new(some(limit))),
            limit,
            children: Vec::new(),
        };
        explore(&mut world, rng, steps);
        let ledger = world.ledger.clone();
        drop(world);
        ledger.verify();
    });
}

type Answer = Pin<Box<dyn Future<Output = Rc<Token>>>>;
struct Common {
    ledger: Ledger,
    remote: Remote,
    /// Clones that are not being polled.
    spare: Vec<Shared<Answer>>,
    /// A clone saw the original panic.
    panicked: bool,
    clones: usize,
}
impl World<'static> for Common {
    type Tag = ();
    type Out = (Shared<Answer>, Caught<Rc<Token>>);
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, (), Self::Out>) {
        match rng.below(12) {
            0..=4 => {
                let Some(mut future) = self.spare.pop() else {
                    return;
                };
                probes.start((), async move {
                    let quiet = poll_fn(|cx| quietly(|| Pin::new(&mut future).poll(cx)));
                    let result = caught(quiet).await;
                    (future, result)
                });
            }
            5..=7 => {
                if let Some(future) = self.spare.first().filter(|_| self.clones < 8) {
                    note(|| "clone".into());
                    let copy = future.clone();
                    self.spare.push(copy);
                    self.clones += 1;
                }
            }
            8 => {
                if self.spare.len() > 1 {
                    note(|| "drop a clone".into());
                    self.spare.swap_remove(rng.below(self.spare.len()));
                    self.clones -= 1;
                }
            }
            9 | 10 => {
                note(|| "wake the inner future".into());
                self.remote.wake(1);
            }
            _ => {
                if self.remote.0.fate.get() == Fate::Wait && rng.chance(40) {
                    let fate = if rng.chance(20) {
                        Fate::Panic
                    } else {
                        Fate::Finish
                    };
                    note(|| format!("{fate:?}"));
                    self.remote.set(fate, 1);
                }
            }
        }
        if let Some(future) = self.spare.first() {
            if let Ok(Some(value)) = catch_unwind(AssertUnwindSafe(|| quietly(|| future.peek()))) {
                assert_eq!(value.id, 0);
                assert_eq!(self.remote.0.fate.get(), Fate::Finish);
            }
        }
    }
    fn ready(&mut self, (): (), (future, result): Self::Out) {
        match result {
            Ok(value) => {
                assert_eq!(value.id, 0);
                assert_eq!(self.remote.0.fate.get(), Fate::Finish);
                // A completed clone answers again.
                let mut again = Probe::new(future.clone());
                assert!(again.poll(true).is_ready());
            }
            Err(payload) => {
                assert_eq!(self.remote.0.fate.get(), Fate::Panic);
                let first = payload.is::<Injected>();
                assert_eq!(first, !self.panicked, "who gets the original panic");
                self.panicked = true;
                assert!(self.ledger.dropped(0), "the future outlives its panic");
            }
        }
        self.spare.push(future);
    }
    fn cancelled(&mut self, (): (), _: bool, _: bool) {
        self.clones -= 1;
        if self.clones == 0 {
            assert!(self.ledger.dropped(0), "nobody holds the future");
        }
    }
    fn idle(&mut self, probes: &Probes<'static, (), Self::Out>) {
        assert!(probes.is_empty() || self.remote.0.fate.get() == Fate::Wait);
    }
}

#[test]
fn shared_future_model() {
    model("shared_future_model", 120, |rng, steps| {
        let ledger = Ledger::new();
        let remote = Remote::new();
        let inner = remote.child(ledger.token());
        let future: Answer = Box::pin(async move { Rc::new(inner.await) });
        let mut world = Common {
            ledger: ledger.clone(),
            remote,
            spare: vec![shared(future)],
            panicked: false,
            clones: 1,
        };
        explore(&mut world, rng, steps);
        drop(world);
        ledger.verify();
    });
}

type Numbers = Pin<Box<dyn Stream<Item = u64>>>;

/// Suspend a few times and wake itself.
async fn rest(times: u64) {
    ritsu_stress::chaos::pause(times as usize).await;
}

/// Add a random stage and apply the same function to the expected elements.
fn stage(rng: &mut Rng, input: Numbers, values: Vec<u64>) -> (Numbers, Vec<u64>) {
    let n = rng.range(1, 4);
    let choice = rng.below(8);
    note(|| format!("stage {choice} with {n}"));
    match choice {
        0 => (
            Box::pin(input.map(|x| x * 3 + 1)),
            values.iter().map(|x| x * 3 + 1).collect(),
        ),
        1 => (
            Box::pin(input.filter(|x| x % 3 != 0)),
            values.into_iter().filter(|x| x % 3 != 0).collect(),
        ),
        2 => {
            let n = rng.below(values.len() + 3);
            (
                Box::pin(input.take(n)),
                values.into_iter().take(n).collect(),
            )
        }
        3 => (
            Box::pin(input.chunks(some(n)).map(|chunk| {
                chunk
                    .iter()
                    .fold(chunk.len() as u64, |sum, x| sum * 7 + x % 100)
            })),
            values
                .chunks(n)
                .map(|chunk| {
                    chunk
                        .iter()
                        .fold(chunk.len() as u64, |sum, x| sum * 7 + x % 100)
                })
                .collect(),
        ),
        4 => (
            Box::pin(input.then(|x| async move {
                rest(x % 3).await;
                x + 5
            })),
            values.iter().map(|x| x + 5).collect(),
        ),
        5 | 6 => (
            Box::pin(
                input
                    .map(|x| async move {
                        rest(x % 4).await;
                        x + 11
                    })
                    .buffered(some(n)),
            ),
            values.iter().map(|x| x + 11).collect(),
        ),
        _ => {
            // This is a barrier, so the elements stay comparable.
            let count = values.len();
            let mut sorted: Vec<u64> = values.iter().map(|x| x ^ 1).collect();
            sorted.sort_unstable();
            let unordered = input
                .map(|x| async move {
                    rest(x % 5).await;
                    x ^ 1
                })
                .buffer_unordered(some(n))
                .chunks(some(count.max(1)))
                .then(|mut items| async move {
                    items.sort_unstable();
                    items
                });
            let flat = stream::unfold(
                (unordered_box(unordered), Vec::new()),
                |(mut source, mut left): (Lists, Vec<u64>)| async move {
                    if left.is_empty() {
                        left = source.next().await?;
                        left.reverse();
                    }
                    let item = left.pop()?;
                    Some((item, (source, left)))
                },
            );
            (Box::pin(flat), sorted)
        }
    }
}
type Lists = Pin<Box<dyn Stream<Item = Vec<u64>>>>;
fn unordered_box(lists: impl Stream<Item = Vec<u64>> + 'static) -> Lists {
    Box::pin(lists)
}

struct Pipeline {
    stream: Slot<Numbers>,
    expected: Vec<u64>,
    at: usize,
    source: Option<ritsu::channel::Sender<u64>>,
    input: Vec<u64>,
    ended: bool,
}
impl World<'static> for Pipeline {
    const KEEPS_WAKER: bool = true;
    type Tag = ();
    type Out = Option<u64>;
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, (), Option<u64>>) {
        if rng.chance(40) {
            // The source delivers some elements or ends.
            let Some(source) = &self.source else { return };
            for _ in 0..rng.range(1, 3) {
                match self.input.pop() {
                    Some(item) => {
                        note(|| format!("feed {item}"));
                        // The pipeline may have dropped the source already.
                        let _ = source.try_send(item);
                    }
                    None => {
                        note(|| "end".into());
                        self.source = None;
                        break;
                    }
                }
            }
        } else if !self.ended {
            let Some(mut stream) = self.stream.lend() else {
                return;
            };
            probes.start((), async move { stream.next().await });
        }
    }
    fn ready(&mut self, (): (), out: Option<u64>) {
        assert_eq!(
            out,
            self.expected.get(self.at).copied(),
            "element {}",
            self.at
        );
        self.ended |= out.is_none();
        self.at += 1;
    }
    fn idle(&mut self, probes: &Probes<'static, (), Option<u64>>) {
        assert!(
            probes.is_empty() || self.source.is_some(),
            "sleeps after the end"
        );
    }
}

#[test]
fn stream_model() {
    model("stream_model", 150, |rng, steps| {
        let mut input: Vec<u64> = (0..rng.below(30)).map(|_| rng.below(1000) as u64).collect();
        let (source, rx) = ritsu::channel::unbounded();
        let mut stream: Numbers = Box::pin(stream::from_receiver(rx));
        let mut expected = input.clone();
        for _ in 0..rng.below(5) {
            (stream, expected) = stage(rng, stream, expected);
        }
        input.reverse();
        let mut world = Pipeline {
            stream: Slot::new(stream),
            expected,
            at: 0,
            source: Some(source),
            input,
            ended: false,
        };
        explore(&mut world, rng, steps);
        // Feed the rest and read to the end.
        if let Some(source) = world.source.take() {
            while let Some(item) = world.input.pop() {
                let _ = source.try_send(item);
            }
        }
        let mut stream = world.stream.take().expect("nobody uses the stream");
        while !world.ended {
            let next = ritsu_stress::chaos::block_on(stream.next());
            world.ready((), next);
        }
    });
}

#[derive(Clone, Copy, Debug)]
enum Run {
    Succeed,
    Fail,
    Panic,
}
fn nanos(n: u64) -> Duration {
    Duration::from_nanos(n)
}

/// One child with a script of runs on virtual time. The model computes when
/// each run starts and how the supervision ends.
#[test]
fn supervise_model() {
    model("supervise_model", 30, |rng, steps| {
        let script: Vec<(Run, u64)> = (0..steps + 1)
            .map(|_| {
                let run = [Run::Succeed, Run::Fail, Run::Panic][rng.below(3)];
                (run, rng.below(12) as u64)
            })
            .collect();
        let restart = [
            Restart::Never,
            Restart::OnFailure,
            Restart::Always,
            Restart::Always,
        ][rng.below(4)];
        let limit = rng.chance(70).then(|| RestartLimit {
            max: rng.below(5) as u32,
            window: nanos(rng.range(1, 60) as u64),
        });
        let (initial, cap) = (rng.below(6) as u64, rng.range(1, 20) as u64);
        let healthy = rng.range(1, 12) as u64;
        let cancel = rng.chance(50).then(|| rng.below(100) as u64);
        note(|| format!("{restart:?} {limit:?} from {initial} to {cap}, healthy {healthy}"));
        note(|| format!("cancel at {cancel:?}, script {script:?}"));
        let mut spec = ChildSpec::new(restart);
        spec.limit = limit;
        spec.backoff = Backoff::exponential(nanos(initial), nanos(cap));
        spec.healthy_after = nanos(healthy);

        // The model. A cancellation counts at the start of its tick.
        let cancelled = |time: u64| cancel.is_some_and(|at| at <= time);
        let (mut time, mut starts, mut recent) = (0, Vec::new(), Vec::new());
        let (mut streak, mut reason) = (0u32, Reason::Shutdown);
        while !cancelled(time) {
            let Some(&(run, length)) = script.get(starts.len()) else {
                break;
            };
            starts.push(time);
            time += length;
            if cancelled(time) {
                break;
            }
            let failed = !matches!(run, Run::Succeed);
            if restart == Restart::Never || restart == Restart::OnFailure && !failed {
                reason = if failed {
                    Reason::Failed
                } else {
                    Reason::Completed
                };
                break;
            }
            if let Some(limit) = limit {
                recent.retain(|&at| nanos(time - at) < limit.window);
                if recent.len() >= limit.max as usize {
                    reason = Reason::Exhausted;
                    break;
                }
                recent.push(time);
            }
            if length >= healthy {
                streak = 0;
            }
            time += (initial * (1 << streak.min(20))).min(cap);
            streak += 1;
        }

        let clock = sim::Clock::default();
        let token = CancellationToken::new();
        let observed = Rc::new(RefCell::new(Vec::new()));
        let (log, runs, timer) = (observed.clone(), script.clone(), clock.clone());
        let mut probe = Probe::new(supervise(spec, clock.clone(), token.clone(), move |_| {
            let index = log.borrow().len();
            log.borrow_mut().push(timer.now());
            let run = runs.get(index).copied();
            let timer = timer.clone();
            async move {
                // The script is over, so wait for the cancellation.
                let Some((run, length)) = run else {
                    return std::future::pending().await;
                };
                if length > 0 {
                    timer.sleep(length).await;
                }
                match run {
                    Run::Succeed => Ok(()),
                    Run::Fail => Err("failed"),
                    Run::Panic => inject(),
                }
            }
        }));
        let report = loop {
            if cancelled(clock.now()) {
                token.cancel();
            }
            let mut report = None;
            while probe.woken() && report.is_none() {
                if let Poll::Ready(value) = probe.poll(rng.chance(50)) {
                    report = Some(value);
                }
            }
            if let Some(report) = report {
                break Some(report);
            }
            if observed.borrow().len() > script.len() {
                break None;
            }
            assert!(clock.now() < 100_000, "supervision never ends");
            clock.advance(1);
        };
        let mut observed = observed.borrow().clone();
        let Some(report) = report else {
            // Only the scripted runs are comparable.
            observed.truncate(script.len());
            assert_eq!(observed, starts);
            return;
        };
        assert_eq!(observed, starts, "start times");
        assert_eq!(report.reason, reason);
        assert_eq!(report.restarts, starts.len().saturating_sub(1) as u64);
        match (
            report.last,
            starts.len().checked_sub(1).map(|last| script[last].0),
        ) {
            (None, None) | (Some(Ok(())), Some(Run::Succeed)) => {}
            (Some(Err(Failure::Error("failed"))), Some(Run::Fail)) => {}
            (Some(Err(Failure::Panic(payload))), Some(Run::Panic)) => {
                assert!(payload.is::<Injected>());
            }
            (last, run) => panic!("{last:?} after {run:?}"),
        }
    });
}

/// Children end in a scripted order. A failure stops the others.
#[test]
fn supervisor_model() {
    model("supervisor_model", 12, |rng, steps| {
        let clock = sim::Clock::default();
        let shutdown = CancellationToken::new();
        let supervisor = Supervisor::<u64, _>::with_clock(shutdown.clone(), clock.clone());
        let mut plans = Vec::new();
        for _ in 0..steps {
            let (length, fails) = (rng.range(1, 60) as u64, rng.chance(20));
            let patience = rng.below(10) as u64;
            let timer = clock.clone();
            let child = supervisor.add(
                ChildSpec::new(Restart::Never),
                move |token: CancellationToken| {
                    let timer = timer.clone();
                    async move {
                        // A stopped child still takes a while.
                        let stopped = async {
                            token.cancelled().await;
                            timer.sleep(patience).await;
                            Ok(())
                        };
                        let work = async {
                            timer.sleep(length).await;
                            if fails {
                                Err(length)
                            } else {
                                Ok(())
                            }
                        };
                        ritsu::future::race(work, stopped).await
                    }
                },
            );
            plans.push((child, length, fails, patience));
        }
        let outside = rng.chance(30).then(|| rng.range(1, 60) as u64);
        note(|| format!("{plans:?}, stop at {outside:?}"));
        let failure = plans.iter().filter(|p| p.2).map(|p| p.1).min();
        let stop = failure.into_iter().chain(outside).min().unwrap_or(u64::MAX);
        let mut probe = Probe::new(supervisor.run());
        let reports = loop {
            if Some(clock.now()) == outside {
                shutdown.cancel();
            }
            let mut done = None;
            while probe.woken() && done.is_none() {
                if let Poll::Ready(reports) = probe.poll(true) {
                    done = Some(reports);
                }
            }
            if let Some(reports) = done {
                break reports;
            }
            assert!(clock.now() < 1000, "the supervisor never ends");
            clock.advance(1);
        };
        assert_eq!(reports.len(), plans.len(), "a report is missing");
        let mut last = 0;
        for (key, report) in reports {
            let plan = plans
                .iter()
                .find(|plan| plan.0 == key)
                .expect("an unknown key");
            let (_, length, fails, patience) = *plan;
            let end = length.min(stop.saturating_add(patience));
            assert!(end >= last, "reports out of order");
            last = end;
            // Ties between the end and the stop may go either way.
            if length < stop {
                let expected = if fails {
                    Reason::Failed
                } else {
                    Reason::Completed
                };
                assert_eq!(report.reason, expected);
            } else if length > stop {
                assert_eq!(report.reason, Reason::Shutdown);
            }
        }
        assert_eq!(clock.now(), last, "waited longer than the children");
    });
}

struct Rate {
    limiter: Rc<RateLimiter<sim::Clock>>,
    clock: sim::Clock,
    capacity: u32,
    period: u64,
    tokens: u32,
    since: u64,
    /// Waiters and their arrival, in the order of their first pending poll.
    queue: Vec<(usize, u32, u64)>,
    next: usize,
}
impl Rate {
    /// Take tokens for a request that arrived at `arrival`, or return when
    /// they are there. The bucket overflows only until the arrival. A waiter
    /// that is served late does not cost the others any tokens.
    fn take(&mut self, count: u32, arrival: u64) -> Result<(), u64> {
        let gained = arrival.saturating_sub(self.since) / self.period;
        if gained >= u64::from(self.capacity - self.tokens) {
            (self.tokens, self.since) = (self.capacity, self.since.max(arrival));
        } else {
            self.tokens += gained as u32;
            self.since += gained * self.period;
        }
        if count <= self.tokens {
            self.tokens -= count;
            return Ok(());
        }
        let due = self.since + u64::from(count - self.tokens) * self.period;
        if self.clock.now() < due {
            return Err(due);
        }
        (self.tokens, self.since) = (0, due);
        Ok(())
    }
}
impl World<'static> for Rate {
    type Tag = (usize, u32);
    type Out = bool;
    fn step(&mut self, rng: &mut Rng, probes: &mut Probes<'static, Self::Tag, bool>) {
        let count = rng.below(self.capacity as usize + 2) as u32;
        match rng.below(10) {
            0..=3 => {
                self.next += 1;
                let limiter = self.limiter.clone();
                probes.start((self.next, count), async move {
                    limiter.acquire(count).await.is_ok()
                });
            }
            4 | 5 => {
                let result = self.limiter.try_acquire(count);
                note(|| format!("try {count}: {result:?}"));
                let now = self.clock.now();
                let expected = if count > self.capacity {
                    Err(Limited::ExceedsCapacity)
                } else if !self.queue.is_empty() {
                    Err(Limited::Queued)
                } else {
                    self.take(count, now)
                        .map_err(|due| Limited::RetryAfter(nanos(due - now)))
                };
                assert_eq!(result, expected);
            }
            _ => {
                let ticks = rng.below(3 * self.period as usize) as u64;
                note(|| format!("advance {ticks}"));
                self.clock.advance(ticks);
            }
        }
    }
    fn ready(&mut self, (id, count): Self::Tag, granted: bool) {
        assert_eq!(granted, count <= self.capacity);
        if !granted {
            return;
        }
        let mut arrival = self.clock.now();
        if let Some(index) = self.queue.iter().position(|waiter| waiter.0 == id) {
            assert_eq!(index, 0, "{id} overtook the queue");
            arrival = self.queue.remove(0).2;
        } else {
            assert!(self.queue.is_empty(), "{id} overtook the queue");
        }
        assert_eq!(self.take(count, arrival), Ok(()), "too fast");
    }
    fn pending(&mut self, &(id, count): &Self::Tag) {
        if !self.queue.iter().any(|waiter| waiter.0 == id) {
            self.queue.push((id, count, self.clock.now()));
        }
    }
    fn cancelled(&mut self, (id, _): Self::Tag, _: bool, _: bool) {
        self.queue.retain(|waiter| waiter.0 != id);
    }
    fn idle(&mut self, _: &Probes<'static, Self::Tag, bool>) {
        if let Some(&(id, count, arrival)) = self.queue.first() {
            let result = self.take(count, arrival);
            assert!(result.is_err(), "{id} sleeps although its tokens are there");
        }
    }
}

#[test]
fn rate_limiter_model() {
    model("rate_limiter_model", 120, |rng, steps| {
        let clock = sim::Clock::default();
        let capacity = rng.range(1, 6) as u32;
        let period = rng.range(1, 9) as u64;
        let limiter = RateLimiter::with_clock(
            clock.clone(),
            NonZeroU32::new(capacity).unwrap(),
            nanos(period),
        );
        let mut world = Rate {
            limiter: Rc::new(limiter),
            clock,
            capacity,
            period,
            tokens: capacity,
            since: 0,
            queue: Vec::new(),
            next: 0,
        };
        explore(&mut world, rng, steps);
    });
}
