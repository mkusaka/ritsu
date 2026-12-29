//! A caller owns its FIFO and waits directly in a lazy, single-seat driver.
use super::*;
use crate::local::{self, LocalTask};
use std::{collections::BTreeMap, sync::OnceLock};

thread_local! {
    static ACTIVE: RefCell<Option<Arc<Inbox>>> = const { RefCell::new(None) };
}

pub(super) fn active() -> Option<Arc<Inbox>> {
    ACTIVE.try_with(|slot| slot.borrow().clone()).ok().flatten()
}

pub(super) fn install(next: Option<Arc<Inbox>>) -> impl Drop {
    struct Restore(Option<Arc<Inbox>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            drop(ACTIVE.replace(self.0.take()));
        }
    }
    Restore(ACTIVE.replace(next))
}

// Only foreign waits and shared registrations need an independently serviced queue.
static FALLBACK: OnceLock<Arc<Home>> = OnceLock::new();
pub(crate) fn helper_home() -> io::Result<Arc<Home>> {
    if FALLBACK.get().is_none() {
        static START: Mutex<()> = Mutex::new(());
        let _start = START.lock().unwrap();
        if FALLBACK.get().is_none() {
            let (homes, _) = Builder::new(1).watch(None).prepare(true)?;
            let home = homes[0].clone();
            std::thread::Builder::new()
                .name("ritsu-io".into())
                .spawn(move || {
                    let driver = &home.shared.driver;
                    let mut scratch = Scratch::new(BATCH);
                    loop {
                        driver.wait(0, true, None, &mut scratch);
                        driver.deliver(&mut scratch);
                    }
                })?;
            let _ = FALLBACK.set(homes[0].clone());
        }
    }
    Ok(FALLBACK.get().unwrap().clone())
}

pub(crate) fn serves(home: &Home) -> bool {
    let same = |other: &Arc<Home>| Arc::ptr_eq(&home.shared, &other.shared);
    if FALLBACK.get().is_some_and(same) {
        return true;
    }
    if let Some(caller) = active() {
        return caller.home.get().is_some_and(same);
    }
    if let Some(worker) = current() {
        return same(&worker.home);
    }
    OUTSIDE
        .try_with(|slot| slot.borrow().as_ref().is_some_and(|homes| same(&homes[0])))
        .unwrap_or(false)
}

#[derive(Default)]
struct Ready {
    root: bool,
    parked: bool,
    tasks: VecDeque<Runnable<Job>>,
    live: BTreeMap<u64, Reference<Job>>,
}

#[derive(Default)]
pub(super) struct Inbox {
    ready: Mutex<Ready>,
    parker: Parker,
    home: OnceLock<Arc<Home>>,
}

impl Inbox {
    pub(super) fn home(&self) -> io::Result<Arc<Home>> {
        if let Some(home) = self.home.get() {
            return Ok(home.clone());
        }
        // Only the owner can initialize this, and never while parked.
        let (homes, _) = Builder::new(1).watch(None).prepare(true)?;
        let _ = self.home.set(homes[0].clone());
        Ok(homes[0].clone())
    }

    fn publish(&self, put: impl FnOnce(&mut Ready)) {
        let mut ready = self.ready.lock().unwrap();
        put(&mut ready);
        if std::mem::take(&mut ready.parked) {
            drop(ready);
            match self.home.get() {
                Some(home) => home.shared.driver.ring(RingAt {
                    worker: 0,
                    in_queue: true,
                }),
                None => self.parker.unpark(),
            }
        }
    }
}

impl Wake for Inbox {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.publish(|ready| ready.root = true);
    }
}

struct Job {
    inbox: Arc<Inbox>,
    id: u64,
}
impl Schedule for Job {
    fn schedule(task: Runnable<Self>) {
        let inbox = task.header().inbox.clone();
        inbox.publish(|ready| ready.tasks.push_back(task));
    }

    fn finished(&self) -> Later {
        // A poll that returns no runnable can also mean an idle task.
        let removed = self.inbox.ready.lock().unwrap().live.remove(&self.id);
        drop(removed);
        Later::default()
    }
}

/// Experimental owner-thread executor. Local futures and their results never cross threads.
#[derive(Default)]
pub struct LocalExecutor {
    inbox: Arc<Inbox>,
    next: Cell<u64>,
    running: Cell<bool>,
    scratch: RefCell<Option<Scratch>>,
    owner: std::marker::PhantomData<Rc<()>>,
}

impl LocalExecutor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn spawn_local<F>(&self, future: F) -> LocalTask<F::Output>
    where
        F: Future + 'static,
        F::Output: 'static,
    {
        let id = self.next.get();
        self.next
            .set(id.checked_add(1).expect("local task numbers exhausted"));
        local::start(future, |number| {
            let (task, handle) = task::new(
                number,
                Job {
                    inbox: self.inbox.clone(),
                    id,
                },
            );
            self.inbox.publish(|ready| {
                ready.live.insert(id, task.reference());
                ready.tasks.push_back(task);
            });
            handle
        })
    }

    fn turn(&self, task: Runnable<Job>) {
        if let Some(again) = budget::scoped(|| task.run()) {
            Job::schedule(again);
        }
    }

    fn check(&self) {
        if let Some(home) = self.inbox.home.get() {
            if !home.shared.driver.duty.is_used() {
                return;
            }
            let mut scratch = self.scratch.take().unwrap_or_else(|| Scratch::new(BATCH));
            home.shared.driver.check_local(&mut scratch);
            self.scratch.replace(Some(scratch));
        }
    }

    /// Run at most one queued task without sleeping.
    pub fn tick(&self) -> bool {
        let _context = self.enter();
        self.check();
        let task = self.inbox.ready.lock().unwrap().tasks.pop_front();
        if let Some(task) = task {
            self.turn(task);
            true
        } else {
            false
        }
    }

    fn enter(&self) -> (impl Drop + '_, impl Drop) {
        struct Reset<'a>(&'a Cell<bool>);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        assert!(
            !self.running.replace(true),
            "local executor already running"
        );
        (Reset(&self.running), install(Some(self.inbox.clone())))
    }

    /// Drive a borrowing root, alternating it with local work.
    pub fn run_until<F: Future>(&self, future: F) -> F::Output {
        let _context = self.enter();
        let mut future = pin!(future);
        let waker = Waker::from(self.inbox.clone());
        let mut cx = Context::from_waker(&waker);
        self.inbox.ready.lock().unwrap().root = true;
        let mut turns = 0u32;
        loop {
            if turns.is_multiple_of(LOOK_AT_EVENTS) {
                self.check();
            }
            turns = turns.wrapping_add(1);
            let mut ready = self.inbox.ready.lock().unwrap();
            if std::mem::take(&mut ready.root) {
                drop(ready);
                if let Poll::Ready(value) = budget::scoped(|| future.as_mut().poll(&mut cx)) {
                    return value;
                }
                ready = self.inbox.ready.lock().unwrap();
            }
            if let Some(task) = ready.tasks.pop_front() {
                drop(ready);
                self.turn(task);
            } else if !ready.root {
                ready.parked = true;
                drop(ready);
                // A kernel wait is already a look; count only consecutive busy turns.
                turns = 1;
                if let Some(home) = self.inbox.home.get() {
                    let driver = &home.shared.driver;
                    let mut scratch = self.scratch.take().unwrap_or_else(|| Scratch::new(BATCH));
                    driver.wait(0, true, None, &mut scratch);
                    self.inbox.ready.lock().unwrap().parked = false;
                    driver.deliver(&mut scratch);
                    self.scratch.replace(Some(scratch));
                } else {
                    self.inbox.parker.park();
                    self.inbox.ready.lock().unwrap().parked = false;
                }
            }
        }
    }
}

impl Drop for LocalExecutor {
    fn drop(&mut self) {
        // A foreign wake may own the runnable between claiming it and publication.
        // Wait for that publication rather than dropping a local future on its sender.
        let live = std::mem::take(&mut self.inbox.ready.lock().unwrap().live);
        let count = live.len();
        for task in live.into_values() {
            task.abort();
        }
        for _ in 0..count {
            loop {
                let task = self.inbox.ready.lock().unwrap().tasks.pop_front();
                if let Some(task) = task {
                    drop(task);
                    break;
                }
                std::thread::yield_now();
            }
        }
        if let Some(home) = self.inbox.home.get() {
            home.shared.driver.close().run();
        }
    }
}
