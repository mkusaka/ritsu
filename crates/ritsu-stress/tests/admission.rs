//! Waiting spawns compete with plain ones, are dropped at random and meet a
//! shutdown. No waiter may sleep while a slot is free.

use ritsu::{
    primitives::ManualResetEvent,
    runtime::{JoinSet, Spawner, TaskGroup},
};
use ritsu_stress::adapter::{
    join, outcome, rejected_future, try_spawn, Handle, Place, Refused, CONSTRUCTORS,
};
use ritsu_stress::chaos::{block_on, maybe, pause, until};
use ritsu_stress::{note, stress, Ledger, Probe, Rng, Slot, Token};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::Poll,
};

type Job = Pin<Box<dyn Future<Output = Token> + Send>>;

/// A job that occupies its slot until its gate opens.
struct Ticket {
    id: usize,
    address: *const (),
    gate: ManualResetEvent,
    begun: Arc<AtomicBool>,
}

fn job(ledger: &Ledger) -> (Ticket, Job) {
    let token = ledger.token();
    let gate = ManualResetEvent::new(false);
    let begun = Arc::new(AtomicBool::new(false));
    let id = token.id;
    let (wait, flag) = (gate.wait(), begun.clone());
    let job: Job = Box::pin(async move {
        flag.store(true, Ordering::SeqCst);
        wait.await;
        token
    });
    let ticket = Ticket {
        id,
        address: std::ptr::from_ref(&*job).cast(),
        gate,
        begun,
    };
    (ticket, job)
}

impl Ticket {
    /// The refused job is this one and was never polled.
    fn returned(&self, ledger: &Ledger, job: Job) {
        assert_eq!(std::ptr::from_ref(&*job).cast(), self.address);
        assert!(
            !self.begun.load(Ordering::SeqCst),
            "polled before admission"
        );
        assert!(!ledger.dropped(self.id));
        drop(job);
        assert!(ledger.dropped(self.id));
    }
}

/// How an admitted job is joined.
enum Joined {
    Handle(Handle<Token>),
    Set,
    Group,
}
type Admission = Result<Joined, (Refused, Job)>;

struct Waiter {
    ticket: Ticket,
    probe: Probe<'static, Admission>,
}

/// One runtime and everything that was submitted to it.
struct Yard {
    ledger: Ledger,
    spawner: Spawner,
    sets: Vec<Slot<JoinSet<Token>>>,
    groups: Vec<Slot<TaskGroup<Token>>>,
    waiters: Vec<Waiter>,
    /// Jobs whose gate is closed. They hold a slot each.
    running: Vec<(Ticket, Joined)>,
    /// Handles of jobs whose gate was opened.
    leaving: Vec<Handle<Token>>,
    slots: usize,
    closed: bool,
}

impl Yard {
    fn wait(&mut self, rng: &mut Rng) {
        let (ticket, job) = job(&self.ledger);
        let set = self.sets[rng.below(self.sets.len())].lend();
        let group = self.groups[rng.below(self.groups.len())].lend();
        let spawner = self.spawner.clone();
        let choice = rng.below(3);
        note(|| format!("wait with job {} by way {choice}", ticket.id));
        let probe = match (choice, set, group) {
            (0, Some(mut set), _) => Probe::new(async move {
                let result = set.spawn_wait(job).await;
                result.map(|_| Joined::Set).map_err(rejected_future)
            }),
            (1, _, Some(mut group)) => Probe::new(async move {
                let result = group.spawn_wait(job).await;
                result.map(|()| Joined::Group).map_err(rejected_future)
            }),
            _ => Probe::new(async move {
                let result = spawner.spawn_wait(job).await;
                result.map(Joined::Handle).map_err(rejected_future)
            }),
        };
        self.waiters.push(Waiter { ticket, probe });
    }

    fn poll(&mut self, index: usize, fresh: bool) {
        let waiter = &mut self.waiters[index];
        let Poll::Ready(result) = waiter.probe.poll(fresh) else {
            return;
        };
        let Waiter { ticket, probe } = self.waiters.swap_remove(index);
        // It must not stay in line.
        probe.retire_settled();
        note(|| format!("job {} admitted: {}", ticket.id, result.is_ok()));
        match result {
            Ok(joined) => self.running.push((ticket, joined)),
            Err((refused, job)) => {
                assert_eq!(refused, Refused::Closed, "the only error of a wait");
                assert!(self.closed, "closed too early");
                ticket.returned(&self.ledger, job);
            }
        }
    }

    fn serve(&mut self, rng: &mut Rng) {
        while let Some(index) = self.waiters.iter().position(|w| w.probe.woken()) {
            self.poll(index, rng.chance(50));
        }
    }

    /// Either every waiter gets in or every slot is taken by a closed gate.
    fn settle(&mut self, rng: &mut Rng) {
        note(|| {
            let (waiters, running) = (self.waiters.len(), self.running.len());
            format!(
                "settle {waiters} waiters, {running} of {} slots",
                self.slots
            )
        });
        until(|| {
            self.serve(rng);
            self.waiters.is_empty() || self.running.len() == self.slots
        });
        assert!(self.running.len() <= self.slots, "too many jobs");
    }

    fn open(&mut self, index: usize) {
        let (ticket, joined) = self.running.swap_remove(index);
        note(|| format!("finish job {}", ticket.id));
        ticket.gate.set();
        if let Joined::Handle(handle) = joined {
            self.leaving.push(handle);
        }
    }
}

#[test]
fn waiting_spawns_are_never_stranded() {
    stress("waiting_spawns_are_never_stranded", |rng| {
        for &(name, make) in CONSTRUCTORS {
            let (workers, capacity) = (rng.range(1, 3), rng.range(1, 4));
            note(|| format!("Runtime::{name} with {workers} workers, capacity {capacity}"));
            let runtime = make(workers, capacity).unwrap();
            let mut yard = Yard {
                ledger: Ledger::new(),
                spawner: runtime.spawner(),
                sets: (0..2).map(|_| Slot::new(runtime.join_set())).collect(),
                groups: (0..2).map(|_| Slot::new(runtime.group())).collect(),
                waiters: Vec::new(),
                running: Vec::new(),
                leaving: Vec::new(),
                slots: workers * capacity,
                closed: false,
            };
            for _ in 0..rng.range(10, 80) {
                match rng.below(12) {
                    0..=3 => yard.wait(rng),
                    4 | 5 if !yard.waiters.is_empty() => {
                        let index = rng.below(yard.waiters.len());
                        yard.poll(index, rng.chance(50));
                    }
                    6 if !yard.waiters.is_empty() => {
                        // This may drop a waiter that was already woken.
                        let index = rng.below(yard.waiters.len());
                        let Waiter { ticket, probe } = yard.waiters.swap_remove(index);
                        note(|| format!("drop the wait for {}, {}", ticket.id, probe.woken()));
                        // It must not stay in line.
                        probe.retire_settled();
                        assert!(!ticket.begun.load(Ordering::SeqCst), "it was submitted");
                        assert!(yard.ledger.dropped(ticket.id));
                    }
                    7 | 8 => {
                        // Compete for a slot that a waiter may have been woken for.
                        let (ticket, job) = job(&yard.ledger);
                        let place = match rng.below(3) {
                            0 => Place::On(rng.below(workers)),
                            _ => Place::Any,
                        };
                        match try_spawn(&yard.spawner, place, job) {
                            Ok(handle) => {
                                note(|| format!("spawn job {} at once", ticket.id));
                                yard.running.push((ticket, Joined::Handle(handle)));
                            }
                            Err((refused, job)) => {
                                assert_eq!(refused, Refused::Full);
                                ticket.returned(&yard.ledger, job);
                            }
                        }
                    }
                    9 | 10 if !yard.running.is_empty() => {
                        for _ in 0..rng.range(1, yard.running.len()) {
                            yard.open(rng.below(yard.running.len()));
                        }
                    }
                    11 => yard.settle(rng),
                    _ => {}
                }
            }
            yard.settle(rng);
            if rng.chance(50) {
                while !yard.running.is_empty() {
                    yard.open(0);
                    yard.settle(rng);
                }
                assert!(yard.waiters.is_empty());
                for handle in yard.leaving.drain(..) {
                    block_on(join(handle)).expect("a job was lost");
                }
                for set in &yard.sets {
                    let mut set = set.take().expect("no waiter uses the set");
                    while let Some((_, result)) = block_on(set.join_next()) {
                        outcome(result).expect("a set lost a job");
                    }
                }
                for group in &yard.groups {
                    let group = group.take().expect("no waiter uses the group");
                    for result in block_on(group.join_all()) {
                        outcome(result).expect("a group lost a job");
                    }
                }
                runtime.shutdown();
            } else {
                // Closing answers every waiter, also those that never ran.
                note(|| "shut down".into());
                yard.closed = true;
                runtime.shutdown();
                until(|| {
                    yard.serve(rng);
                    yard.waiters.is_empty()
                });
            }
            let ledger = yard.ledger.clone();
            drop(yard);
            ledger.verify();
        }
    });
}

/// The same with threads, tasks on other runtimes and short jobs. Every
/// caller retries until its jobs are in, so a stranded one hangs.
#[test]
fn admission_storm() {
    stress("admission_storm", |rng| {
        for &(name, make) in CONSTRUCTORS {
            let (workers, capacity) = (rng.range(1, 3), rng.range(1, 3));
            note(|| format!("Runtime::{name} with {workers} workers, capacity {capacity}"));
            let runtime = make(workers, capacity).unwrap();
            let close = rng.chance(30);
            let ledger = Ledger::new();
            let callers: Vec<_> = (0..rng.range(1, 4))
                .map(|_| {
                    let (spawner, ledger) = (runtime.spawner(), ledger.clone());
                    let mut rng = rng.fork();
                    std::thread::spawn(move || {
                        block_on(async {
                            let mut set = spawner.join_set();
                            for _ in 0..rng.range(1, 30) {
                                let polls = rng.below(3);
                                let make = || {
                                    let token = ledger.token();
                                    async move {
                                        pause(polls).await;
                                        token
                                    }
                                };
                                if rng.chance(30) {
                                    // Compete without waiting.
                                    drop(spawner.spawn(make()).map(|task| task.detach()));
                                    continue;
                                }
                                let before = set.len();
                                match maybe(&mut rng, set.spawn_wait(make())).await {
                                    Some(Ok(_)) => assert_eq!(set.len(), before + 1),
                                    Some(Err(error)) => {
                                        assert!(close && error.is_closed(), "{error}");
                                        return;
                                    }
                                    None => assert_eq!(set.len(), before),
                                }
                            }
                            while let Some((_, result)) = set.join_next().await {
                                let done = outcome(result);
                                if !close {
                                    done.expect("a job was lost");
                                }
                            }
                        });
                    })
                })
                .collect();
            if close {
                std::thread::sleep(std::time::Duration::from_micros(rng.below(300) as u64));
                runtime.shutdown();
                callers.into_iter().for_each(|t| t.join().unwrap());
            } else {
                callers.into_iter().for_each(|t| t.join().unwrap());
                runtime.shutdown();
            }
            ledger.verify();
        }
    });
}
