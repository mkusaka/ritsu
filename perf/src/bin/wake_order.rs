//! Single-owner comparison. See perf/wake-order.md for the queue invariant.
#![forbid(unsafe_code)]

use ritsu::sync::Notify;
use std::{
    collections::VecDeque,
    future::{poll_fn, Future},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Wake, Waker},
    thread::{self, ThreadId},
    time::Instant,
};

struct Entry {
    id: usize,
    since: Instant,
    turn: usize,
}

struct Ready {
    fifo: VecDeque<Entry>,
    preferred: Option<Entry>,
    queued: Vec<bool>,
    budget: usize,
    cap: usize,
    turns: usize,
    polling: Option<usize>,
}
impl Ready {
    fn new(tasks: usize, cap: usize) -> Self {
        Self {
            fifo: VecDeque::with_capacity(tasks),
            preferred: None,
            queued: vec![false; tasks],
            budget: cap,
            cap,
            turns: 0,
            polling: None,
        }
    }
    fn offer(&mut self, id: usize, local: bool) {
        if std::mem::replace(&mut self.queued[id], true) {
            return;
        }
        let entry = Entry {
            id,
            since: Instant::now(),
            turn: self.turns,
        };
        if local && self.cap > 0 && self.polling.is_some_and(|current| current != id) {
            if let Some(old) = self.preferred.replace(entry) {
                self.fifo.push_back(old);
            }
        } else {
            self.fifo.push_back(entry);
        }
    }
    fn take(&mut self) -> (usize, u128, usize) {
        let entry = if self.preferred.is_some() && self.budget > 0 {
            self.budget -= 1;
            self.preferred.take().unwrap()
        } else {
            self.budget = self.cap;
            self.fifo
                .pop_front()
                .or_else(|| self.preferred.take())
                .expect("continuous work")
        };
        assert!(std::mem::take(&mut self.queued[entry.id]));
        self.turns += 1;
        let age = self.turns - entry.turn;
        assert!(age <= self.queued.len() * (self.cap + 1) + 1);
        self.polling = Some(entry.id);
        (entry.id, entry.since.elapsed().as_nanos(), age)
    }
}

struct Signal {
    ready: Arc<Mutex<Ready>>,
    owner: ThreadId,
    id: usize,
}
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref()
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.ready
            .lock()
            .unwrap()
            .offer(self.id, self.owner == thread::current().id());
    }
}

type Job = Pin<Box<dyn Future<Output = ()>>>;
const POLLS: usize = 524_288;
const WARM: usize = 4096;

fn trial(round: usize, cap: usize, other: usize) {
    let tasks = other + 2;
    let ready = Arc::new(Mutex::new(Ready::new(tasks, cap)));
    let wakes: Vec<_> = (0..tasks)
        .map(|id| {
            Waker::from(Arc::new(Signal {
                ready: ready.clone(),
                owner: thread::current().id(),
                id,
            }))
        })
        .collect();
    let pair = [Notify::new(), Notify::new()];
    let mut jobs: Vec<Job> = Vec::with_capacity(tasks);
    for side in 0..2 {
        let local = pair[side].clone();
        let peer = pair[1 - side].clone();
        jobs.push(Box::pin(async move {
            loop {
                local.notified().await;
                peer.notify_one();
            }
        }));
    }
    for _ in 0..other {
        jobs.push(Box::pin(poll_fn(|cx| {
            cx.waker().wake_by_ref();
            Poll::Pending
        })));
    }
    // Both peers wait before the first signal.
    for side in 0..2 {
        assert!(jobs[side]
            .as_mut()
            .poll(&mut Context::from_waker(&wakes[side]))
            .is_pending());
    }
    pair[0].notify_one();
    for wake in &wakes[2..] {
        wake.wake_by_ref();
    }
    let mut delays = [Vec::with_capacity(POLLS), Vec::with_capacity(POLLS)];
    let mut max = [0; 2];
    let mut counts = vec![0usize; tasks];
    let mut start = Instant::now();
    for turn in 0..WARM + POLLS {
        if turn == WARM {
            start = Instant::now();
        }
        let (id, ns, age) = ready.lock().unwrap().take();
        if turn >= WARM {
            let class = usize::from(id >= 2);
            delays[class].push(ns);
            max[class] = max[class].max(age);
            counts[id] += 1;
        }
        assert!(jobs[id]
            .as_mut()
            .poll(&mut Context::from_waker(&wakes[id]))
            .is_pending());
        ready.lock().unwrap().polling = None;
    }
    let elapsed = start.elapsed().as_nanos();
    assert!(counts.iter().all(|n| *n > 0));
    assert!(counts[0].abs_diff(counts[1]) <= 1);
    for (class, samples) in delays.iter_mut().enumerate() {
        let n = samples.len();
        if n == 0 {
            continue;
        }
        samples.sort_unstable();
        let group = if class == 0 { "pair" } else { "background" };
        println!(
            "{round},{cap},{other},{group},{n},{},{},{},{},{elapsed}",
            samples[n / 2],
            samples[n * 99 / 100],
            samples[n * 999 / 1000],
            max[class]
        );
    }
}

fn main() {
    println!("round,limit,background,class,polls,p50_ns,p99_ns,p999_ns,max_dispatches,total_ns");
    for round in 0..9 {
        for load in [0, 4, 32] {
            let mut caps = [0, 1, 3];
            caps.rotate_left(round % 3);
            for cap in caps {
                trial(round, cap, load);
            }
        }
    }
}

#[test]
fn replacement_preserves_queue_age_and_duplicates_do_not_jump() {
    let mut ready = Ready::new(4, 1);
    ready.offer(0, false);
    assert_eq!(ready.take().0, 0);
    ready.offer(1, true);
    ready.offer(2, true);
    ready.offer(1, true);
    ready.offer(3, false);
    assert_eq!(ready.take().0, 2);
    ready.offer(0, true);
    assert_eq!(ready.take().0, 1);
    assert_eq!(ready.take().0, 0);
    assert_eq!(ready.take().0, 3);
    assert!(ready.queued.iter().all(|v| !*v));
}

#[test]
fn hot_chain_cannot_starve_oldest_even_with_repeated_wakes() {
    let mut ready = Ready::new(3, 3);
    ready.offer(0, false);
    ready.offer(2, false);
    for id in [0, 1, 0, 1] {
        assert_eq!(ready.take().0, id);
        ready.offer(1 - id, true);
        ready.offer(1 - id, true);
    }
    assert_eq!(ready.take().0, 2);
    assert_eq!(ready.take().0, 0);
}
