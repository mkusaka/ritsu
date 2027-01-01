//! Random single-thread histories and focused handoffs of one task. Every model step
//! can also happen inside a poll or a destructor. Miri runs the same file.
use ritsu_core_proto::task::{
    self, Handle, JoinError, Later, Reference, Retired, Runnable, Schedule,
};
use std::{
    collections::VecDeque,
    future::Future,
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc, Mutex,
    },
    task::{Context, Poll, Wake, Waker},
};

struct Rng(u64);
impl Rng {
    fn below(&mut self, limit: u64) -> u64 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % limit
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// The scheduler runs the task if it is queued.
    Run,
    Wake,
    /// Wake through a clone and drop that.
    WakeOwned,
    Abort,
    Poll,
    /// Poll the handle with a different waker than before.
    PollElsewhere,
    Cancel,
    Detach,
    DropHandle,
    /// The scheduler goes away with the task in its queue.
    DropQueue,
}

#[derive(Clone, Debug)]
struct Turn {
    inside: Vec<Step>,
    end: End,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Pending,
    Ready,
    Panic,
}

/// What the task has to do according to its documentation.
#[derive(Debug, Default)]
struct Model {
    queued: bool,
    running: bool,
    abort: bool,
    ended: Option<Result<(), bool>>,
    polls: usize,
    /// The handle is waiting and has to be woken by the end.
    waiting: bool,
}
impl Model {
    fn wake(&mut self) {
        self.queued |= self.ended.is_none();
    }
}

struct World {
    model: Mutex<Model>,
    queue: Mutex<VecDeque<Runnable<Header>>>,
    waker: Mutex<Option<Waker>>,
    reference: Mutex<Option<Reference<Header>>>,
    handle: Mutex<Option<Handle<Output>>>,
    turns: Mutex<VecDeque<Turn>>,
    destructor: Mutex<Turn>,
    futures: AtomicUsize,
    outputs: AtomicUsize,
    finished: AtomicUsize,
    notified: Arc<Bell>,
    other: Arc<Bell>,
}

#[derive(Default)]
struct Bell(AtomicUsize);
impl Wake for Bell {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Relaxed);
    }
}

struct Unlisted;
impl Schedule for Unlisted {
    fn schedule(_: Runnable<Self>) {
        unreachable!()
    }
}

#[test]
fn a_mutable_self_borrow_survives_a_wake_and_worker_change() {
    let (task, mut handle) = task::new(
        async {
            let mut value = std::cell::Cell::new(0);
            let borrowed = value.get_mut();
            std::future::poll_fn(|cx| {
                if *borrowed == 0 {
                    *borrowed = 41;
                    cx.waker().wake_by_ref();
                    Poll::Pending
                } else {
                    Poll::Ready(())
                }
            })
            .await;
            *borrowed += 1;
            value
        },
        Unlisted,
    );
    let next = task.run().unwrap();
    std::thread::spawn(move || assert!(next.run().is_none()))
        .join()
        .unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(
        Pin::new(&mut handle).poll(&mut cx),
        Poll::Ready(Ok(std::cell::Cell::new(42)))
    );
}

#[test]
fn the_last_waker_drops_an_unregistered_future_in_place() {
    // No runtime roll keeps this detached task alive after its first pending poll.
    struct Pending {
        address: std::cell::Cell<usize>,
        waker: Arc<Mutex<Option<Waker>>>,
        dropped: Arc<AtomicUsize>,
        _pin: std::marker::PhantomPinned,
    }
    impl Future for Pending {
        type Output = ();
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            self.address.set(std::ptr::from_ref(&*self).addr());
            *self.waker.lock().unwrap() = Some(cx.waker().clone());
            Poll::Pending
        }
    }
    impl Drop for Pending {
        fn drop(&mut self) {
            assert_eq!(self.address.get(), std::ptr::from_ref(self).addr());
            self.dropped.fetch_add(1, Relaxed);
        }
    }
    let waker = Arc::new(Mutex::new(None));
    let dropped = Arc::new(AtomicUsize::new(0));
    let future = Pending {
        address: Default::default(),
        waker: waker.clone(),
        dropped: dropped.clone(),
        _pin: std::marker::PhantomPinned,
    };
    let (task, handle) = task::new(future, Unlisted);
    handle.detach();
    assert!(task.run().is_none());
    let last = waker.lock().unwrap().take().unwrap();
    assert_eq!(dropped.load(Relaxed), 0);
    std::thread::spawn(move || drop(last)).join().unwrap();
    assert_eq!(dropped.load(Relaxed), 1);
}

#[test]
fn wakes_place_waiters_before_dropping_detached_output() {
    struct Place(Arc<Bell>);
    impl Schedule for Place {
        fn schedule(_: Runnable<Self>) {
            unreachable!()
        }
        fn finished(&self, _: Retired) -> Later {
            std::iter::once(Waker::from(self.0.clone())).collect()
        }
    }
    struct Snapshot(Arc<Bell>, Arc<AtomicUsize>);
    impl Drop for Snapshot {
        fn drop(&mut self) {
            let Snapshot(bell, seen) = self;
            seen.store(bell.0.load(Relaxed), Relaxed);
        }
    }
    let bell = Arc::new(Bell::default());
    let seen = Arc::new(AtomicUsize::new(0));
    let output = Snapshot(bell.clone(), seen.clone());
    let (task, handle) = task::new(async move { output }, Place(bell));
    handle.detach();
    assert!(task.run().is_none());
    assert_eq!(seen.load(Relaxed), 1);
}

struct Header(Arc<World>);
impl Schedule for Header {
    fn schedule(task: Runnable<Self>) {
        let world = task.header().0.clone();
        let mut queue = world.queue.lock().unwrap();
        assert!(queue.is_empty(), "two rights for one task");
        queue.push_back(task);
    }
    fn finished(&self, _: Retired) -> Later {
        self.0.finished.fetch_add(1, Relaxed);
        Later::default()
    }
}

struct Output(Arc<World>);
impl Drop for Output {
    fn drop(&mut self) {
        self.0.outputs.fetch_sub(1, Relaxed);
    }
}

struct Script {
    world: Arc<World>,
    // Shows a moved future to the test and a use after drop to Miri.
    address: Option<usize>,
    memory: Box<u8>,
    _pinned: std::marker::PhantomPinned,
}
impl Future for Script {
    type Output = Output;
    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Output> {
        let here = &*self as *const Self as usize;
        let world = self.world.clone();
        assert_eq!(*self.memory, 7);
        if let Some(before) = self.address {
            assert_eq!(before, here, "the future moved");
        } else {
            // SAFETY: a number is written, nothing moves.
            #[allow(unsafe_code)]
            unsafe {
                self.get_unchecked_mut().address = Some(here)
            };
        }
        *world.waker.lock().unwrap() = Some(context.waker().clone());
        let turn = world.turns.lock().unwrap().pop_front();
        let turn = turn.unwrap_or(Turn {
            inside: vec![],
            end: End::Pending,
        });
        world.perform(&turn.inside);
        match turn.end {
            End::Pending => Poll::Pending,
            End::Ready => {
                world.outputs.fetch_add(1, Relaxed);
                Poll::Ready(Output(world))
            }
            End::Panic => panic!("scripted"),
        }
    }
}
impl Drop for Script {
    fn drop(&mut self) {
        let world = self.world.clone();
        world.futures.fetch_sub(1, Relaxed);
        if let Some(before) = self.address {
            assert_eq!(before, self as *const Self as usize, "moved before drop");
        }
        let turn = world.destructor.lock().unwrap().clone();
        world.perform(&turn.inside);
        if turn.end == End::Panic {
            panic!("scripted");
        }
    }
}

impl World {
    fn perform(self: &Arc<Self>, steps: &[Step]) {
        for &step in steps {
            self.step(step);
        }
    }

    fn step(self: &Arc<Self>, step: Step) {
        match step {
            Step::Run => self.run(),
            Step::Wake | Step::WakeOwned => {
                let Some(waker) = self.waker.lock().unwrap().clone() else {
                    return;
                };
                self.model.lock().unwrap().wake();
                if step == Step::Wake {
                    waker.wake_by_ref();
                } else {
                    waker.wake();
                }
            }
            Step::Abort => {
                // The list of tasks lets go of a task when it aborts it.
                let Some(reference) = self.reference.lock().unwrap().take() else {
                    return;
                };
                let mut model = self.model.lock().unwrap();
                model.wake();
                model.abort = true;
                drop(model);
                reference.abort();
            }
            Step::Poll => self.poll(&self.notified),
            Step::PollElsewhere => self.poll(&self.other),
            Step::Cancel => {
                let handle = self.handle.lock().unwrap();
                let Some(handle) = &*handle else { return };
                let mut model = self.model.lock().unwrap();
                model.wake();
                model.abort = true;
                drop(model);
                handle.abort();
            }
            Step::Detach => {
                let handle = self.handle.lock().unwrap().take();
                self.model.lock().unwrap().waiting = false;
                if let Some(handle) = handle {
                    handle.detach();
                }
            }
            Step::DropHandle => {
                let Some(handle) = self.handle.lock().unwrap().take() else {
                    return;
                };
                let mut model = self.model.lock().unwrap();
                model.waiting = false;
                model.wake();
                model.abort = true;
                drop(model);
                drop(handle);
            }
            Step::DropQueue => {
                let Some(task) = self.pop() else { return };
                self.model.lock().unwrap().queued = false;
                self.model.lock().unwrap().running = true;
                drop(task);
                self.end(Err(false));
            }
        }
    }

    fn pop(&self) -> Option<Runnable<Header>> {
        let task = self.queue.lock().unwrap().pop_front();
        let model = self.model.lock().unwrap();
        // Every accepted wake put the task here, and nothing else did. A wake during
        // a turn comes here only after it.
        assert_eq!(task.is_some(), model.queued && !model.running, "{model:?}");
        task
    }

    fn run(self: &Arc<Self>) {
        let Some(task) = self.pop() else { return };
        let mut model = self.model.lock().unwrap();
        model.queued = false;
        model.running = true;
        let cancel = model.abort;
        model.polls += usize::from(!cancel);
        drop(model);
        let next = self.turns.lock().unwrap().front().map(|turn| turn.end);
        let next = next.unwrap_or(End::Pending);
        let again = task.run();
        if cancel {
            assert!(again.is_none());
            return self.end(Err(false));
        }
        match next {
            End::Pending => {
                let mut model = self.model.lock().unwrap();
                model.running = false;
                assert_eq!(again.is_some(), model.queued, "a wake during a poll");
                drop(model);
                self.queue.lock().unwrap().extend(again);
            }
            End::Ready => self.end(Ok(())),
            End::Panic => self.end(Err(true)),
        }
    }

    fn end(&self, mut result: Result<(), bool>) {
        if self.destructor.lock().unwrap().end == End::Panic {
            result = Err(true);
        }
        let mut model = self.model.lock().unwrap();
        assert!(model.ended.is_none());
        model.ended = Some(result);
        model.queued = false;
        model.running = false;
        assert_eq!(self.futures.load(Relaxed), 0, "destroyed at the end");
        assert_eq!(self.finished.load(Relaxed), 1);
        let rung = self.notified.0.load(Relaxed) + self.other.0.load(Relaxed);
        assert_eq!(
            rung,
            usize::from(model.waiting),
            "one call of the last waker"
        );
    }

    fn poll(&self, bell: &Arc<Bell>) {
        let mut slot = self.handle.lock().unwrap();
        let Some(handle) = slot.as_mut() else { return };
        let waker = Waker::from(bell.clone());
        let polled = Pin::new(handle).poll(&mut Context::from_waker(&waker));
        let mut model = self.model.lock().unwrap();
        match polled {
            Poll::Pending => {
                assert!(model.ended.is_none());
                model.waiting = true;
            }
            Poll::Ready(result) => {
                assert_eq!(self.outputs.load(Relaxed), usize::from(result.is_ok()));
                let result = match result {
                    Ok(_) => Ok(()),
                    Err(JoinError::Cancelled) => Err(false),
                    Err(JoinError::Panicked(_)) => Err(true),
                    Err(JoinError::Full | JoinError::Late | JoinError::Closed) => {
                        unreachable!("no scope")
                    }
                };
                assert_eq!(model.ended, Some(result));
                model.waiting = false;
                drop(model);
                *slot = None;
            }
        }
    }
}

fn steps(rng: &mut Rng, count: u64, outside: bool) -> Vec<Step> {
    (0..rng.below(count + 1))
        .map(|_| match rng.below(24) {
            0..=9 if outside => Step::Run,
            0..=11 => Step::Wake,
            12..=13 => Step::WakeOwned,
            14..=16 => Step::Poll,
            17..=18 => Step::PollElsewhere,
            19 => Step::Cancel,
            20 => Step::Abort,
            21 => Step::Detach,
            22 => Step::DropHandle,
            _ if outside => Step::DropQueue,
            _ => Step::Wake,
        })
        .collect()
}

fn history(seed: u64) {
    let mut rng = Rng(seed);
    let end = |rng: &mut Rng, often| match rng.below(often) {
        0 => End::Panic,
        1 => End::Ready,
        _ => End::Pending,
    };
    let turns = (0..5).map(|_| Turn {
        inside: steps(&mut rng, 3, false),
        end: end(&mut rng, 6),
    });
    let turns = turns.collect();
    // The bodies of a poll and a destructor poll the handle only from outside,
    // because the test holds its lock meanwhile.
    let destructor = Turn {
        inside: steps(&mut rng, 2, false),
        end: end(&mut rng, 8),
    };
    let world = Arc::new(World {
        model: Mutex::new(Model {
            queued: true,
            ..Model::default()
        }),
        queue: Mutex::default(),
        waker: Mutex::default(),
        reference: Mutex::default(),
        handle: Mutex::default(),
        turns: Mutex::new(turns),
        destructor: Mutex::new(destructor),
        futures: AtomicUsize::new(1),
        outputs: AtomicUsize::new(0),
        finished: AtomicUsize::new(0),
        notified: Arc::default(),
        other: Arc::default(),
    });
    let script = Script {
        world: world.clone(),
        address: None,
        memory: Box::new(7),
        _pinned: std::marker::PhantomPinned,
    };
    let (task, handle) = task::new(script, Header(world.clone()));
    *world.reference.lock().unwrap() = Some(task.reference());
    *world.handle.lock().unwrap() = Some(handle);
    Header::schedule(task);
    let steps = steps(&mut rng, 30, true);
    world.perform(&steps);
    // Cleaning up is a history as well.
    for step in [Step::DropHandle, Step::Abort, Step::Run, Step::Wake] {
        world.step(step);
    }
    if world.model.lock().unwrap().ended.is_none() {
        // Detached earlier and out of references. Only a queue can still end it.
        world.step(Step::DropQueue);
    }
    *world.waker.lock().unwrap() = None;
    if world.model.lock().unwrap().ended.is_some() {
        assert_eq!(world.futures.load(Relaxed), 0);
        assert_eq!(world.outputs.load(Relaxed), 0);
        assert_eq!(Arc::strong_count(&world), 1, "the task was not freed");
    }
}

#[test]
fn histories_agree_with_the_model() {
    // Scripted panics are part of most histories.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let count = if cfg!(miri) { 100 } else { 50_000 };
    let first = std::env::var("RITSU_SEED").ok();
    let first: Option<u64> = first.map(|seed| seed.parse().unwrap());
    let seeds = first.map_or(0..count, |seed| seed..seed + 1);
    let mut failure = None;
    for seed in seeds {
        if let Err(panic) = catch_unwind(AssertUnwindSafe(|| history(seed))) {
            let text = panic.downcast_ref::<String>().cloned();
            let text = text.or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()));
            failure = Some((seed, text));
            break;
        }
    }
    std::panic::set_hook(hook);
    assert!(failure.is_none(), "RITSU_SEED={failure:?}");
}
