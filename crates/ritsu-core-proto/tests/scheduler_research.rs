//! Single-thread dispatch experiment. Real task rights and wakes, simulated driver and peer.
use ritsu_core_proto::task::{self, Handle, Runnable, Schedule};
use std::{
    cell::RefCell,
    collections::VecDeque,
    future::poll_fn,
    sync::{Arc, Mutex},
    task::{Poll, Wake, Waker},
};

struct Header;

#[derive(Default)]
struct Dispatch {
    fifo: VecDeque<Runnable<Header>>,
    capture: bool,
    selected: Option<Runnable<Header>>,
    pushes: usize,
    now: usize,
    due: usize,
    shortened: usize,
}

// Virtual microseconds. A publication may shorten but never postpone a scan.
const FAST: usize = 700;
const IO: usize = 4_000;

impl Dispatch {
    fn cover_work(&mut self) {
        if self.now + FAST < self.due {
            self.due = self.now + FAST;
            self.shortened += 1;
        }
    }

    fn scan(&mut self, interval: usize) {
        self.now = self.due;
        self.due += interval;
        if !self.fifo.is_empty() {
            self.cover_work();
        }
    }
}

thread_local! {
    static DISPATCH: RefCell<Dispatch> = RefCell::default();
}

impl Schedule for Header {
    fn schedule(task: Runnable<Self>) {
        DISPATCH.with_borrow_mut(|d| {
            if d.capture && d.fifo.is_empty() && d.selected.is_none() {
                d.selected = Some(task);
            } else {
                d.fifo.push_back(task);
                d.pushes += 1;
                d.cover_work();
            }
        });
    }
}

fn peer() -> Option<Runnable<Header>> {
    DISPATCH.with_borrow_mut(|d| d.fifo.pop_front())
}

// Only the test harness sees the executor's original context. Never infer trust
// from the number of callbacks, the address of a waker or the socket's owner.
fn waiting() -> (Waker, Handle<()>) {
    let saved = Arc::new(Mutex::new(None));
    let slot = saved.clone();
    let mut first = true;
    let (task, handle) = task::new(
        poll_fn(move |cx| {
            if std::mem::take(&mut first) {
                *slot.lock().unwrap() = Some(cx.waker().clone());
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        }),
        Header,
    );
    assert!(task.run().is_none());
    let waker = saved.lock().unwrap().take().unwrap();
    (waker, handle)
}

fn deliver(original: &Waker, supplied: &Waker, singleton: bool) -> Option<Runnable<Header>> {
    // Model registration and delivery together. Store the runtime's own clone on a match.
    let direct = singleton && original.will_wake(supplied);
    let stored = if direct { original } else { supplied }.clone();
    DISPATCH.with_borrow_mut(|d| d.capture = direct);
    stored.wake();
    DISPATCH.with_borrow_mut(|d| {
        d.capture = false;
        d.selected.take()
    })
}

struct Forward(Waker, Arc<Mutex<bool>>);

impl Wake for Forward {
    fn wake(self: Arc<Self>) {
        self.0.wake_by_ref();
        // Stop here. Could an idle peer claim the task without our return?
        *self.1.lock().unwrap() = DISPATCH.with_borrow(|d| !d.fifo.is_empty());
    }
}

#[test]
fn only_a_runtime_wake_can_bypass_publication() {
    for blind in [true, false] {
        let (wake, handle) = waiting();
        let visible = Arc::new(Mutex::new(false));
        let wrapper = Waker::from(Arc::new(Forward(wake.clone(), visible.clone())));
        assert!(!wake.will_wake(&wrapper));
        // Negative control: mislabel a forwarding callback as the runtime original.
        let original = if blind { &wrapper } else { &wake };
        let selected = deliver(original, &wrapper, true);
        assert_eq!(*visible.lock().unwrap(), !blind);
        println!(
            "blind={blind}: hidden at callback stop={}",
            selected.is_some()
        );
        assert!(selected.or_else(peer).unwrap().run().is_none());
        assert!(handle.is_finished());
    }
}

#[test]
fn older_work_abort_and_duplicate_wake() {
    let (first, a) = waiting();
    let (second, b) = waiting();
    first.wake();
    assert!(deliver(&second, &second, true).is_none());
    assert!(peer().unwrap().run().is_none());
    assert!(a.is_finished() && !b.is_finished());
    second.wake();
    assert!(peer().unwrap().run().is_none());
    assert!(b.is_finished() && peer().is_none());

    let (wake, c) = waiting();
    let selected = deliver(&wake, &wake, true).unwrap();
    c.abort();
    wake.wake_by_ref();
    assert!(selected.run().is_none());
    assert!(deliver(&wake, &wake, true).is_none());
    assert!(peer().is_none());
    assert!(ritsu_core_proto::runtime::block_on(c)
        .unwrap_err()
        .is_cancelled());
}

#[test]
fn a_lone_publication_and_a_missed_claim_keep_fast_coverage() {
    for phase in 0..IO {
        let (wake, handle) = waiting();
        DISPATCH.with_borrow_mut(|d| {
            d.now = phase;
            d.due = IO;
        });
        wake.wake();
        DISPATCH.with_borrow_mut(|d| {
            assert!(d.due - phase <= FAST);
            // The first helper blocks elsewhere. Keep covering the unclaimed task.
            d.scan(IO);
            assert_eq!(d.due - d.now, FAST);
        });
        assert!(peer().unwrap().run().is_none());
        assert!(handle.is_finished());
    }
}

#[test]
fn count_dispatch_and_outer_inspections() {
    const END: usize = 100_000;
    for (batch, gap, fallback) in [(1, 200, 0), (1, 50, 0), (5, 1000, 0), (1, 200, 10)] {
        for split in [false, true] {
            let interval = if split { IO } else { FAST };
            let mut scans = 0;
            DISPATCH.replace(Dispatch {
                due: interval,
                ..Dispatch::default()
            });
            for now in (0..END).step_by(gap) {
                DISPATCH.with_borrow_mut(|d| {
                    while d.due <= now {
                        scans += 1;
                        d.scan(interval);
                    }
                    d.now = now;
                });
                let mut handles = Vec::new();
                for _ in 0..batch {
                    let (waker, handle) = waiting();
                    handles.push(handle);
                    let eligible =
                        batch == 1 && (fallback == 0 || !(now / gap).is_multiple_of(fallback));
                    if let Some(task) = deliver(&waker, &waker, split && eligible) {
                        assert!(task.run().is_none());
                    }
                }
                while let Some(task) = peer() {
                    assert!(task.run().is_none());
                }
                assert!(handles.iter().all(Handle::is_finished));
            }
            let (pushes, shortened) = DISPATCH.with_borrow_mut(|d| {
                while d.due < END {
                    scans += 1;
                    d.scan(interval);
                }
                (d.pushes, d.shortened)
            });
            let replies = END / gap * batch;
            println!("batch={batch} fallback={fallback} split={split} replies={replies} pushes={pushes} scans={scans} shortened={shortened}");
            if split && batch == 1 {
                assert_eq!(pushes, replies.checked_div(fallback).unwrap_or(0));
                assert!(scans * 2 < END / FAST);
            } else {
                assert_eq!(pushes, replies);
            }
        }
    }
}
