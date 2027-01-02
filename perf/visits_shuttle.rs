// Loaded as a child of tests/offer_shuttle.rs in the archived candidate.
use super::*;
use marks::Queued;
#[path = "../src/runtime/queue.rs"]
mod queue;
use queue::Queue;

type Tasks = Arc<Mutex<Queue<usize, ()>>>;

struct Nap {
    own: Tasks,
    peer: Tasks,
    publisher: Option<JoinHandle<bool>>,
    stale: bool,
}

impl Sleeper for Nap {
    fn ends(&mut self) -> bool {
        false
    }
    fn has_work(&mut self, _: &mut Me) -> bool {
        !self.stale && self.own.lock().unwrap().len() != 0
    }
    fn waits_at(&mut self, _: &mut Me, peer: usize) -> bool {
        assert_eq!(peer, 1);
        self.peer.lock().unwrap().movable() != 0
    }
    fn wait(&mut self, _: &mut Me, _: bool, _: bool) {
        assert!(
            self.publisher.take().unwrap().join().unwrap(),
            "work without a ring"
        );
    }
    fn has_events(&mut self) -> bool {
        false
    }
    fn keep(&mut self, _: bool) {}
    fn kept(&mut self) -> Option<bool> {
        None
    }
    fn deliver(&mut self, _: &mut Me, _: bool) {}
    fn patrol(&mut self, _: &mut Me) {}
    fn ring(&mut self, _: RingAt) {}
    fn note(&mut self, _: Note) {}
}

fn race(transfer: bool, broken: bool) {
    let count = std::sync::Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    shuttle::check_dfs(
        move || {
            counted.fetch_add(1, Relaxed);
            let (duty, mut places) = Duty::new(3, false);
            let duty = Arc::new(duty);
            let own = Arc::new(Mutex::new(Queue::new(())));
            let peer = Arc::new(Mutex::new(Queue::new(())));
            // Worker 0 skipped a speculative empty visit. A publisher either
            // targets 0 or steals from 2 before entering a blocking poll on 1.
            let (src, dst, there) = (own.clone(), peer.clone(), duty.clone());
            let publisher = shuttle::thread::spawn(move || {
                let claim = if transfer {
                    let mut batch = Vec::new();
                    let mut victim = Queue::new(());
                    for task in 0..3 {
                        victim.enqueue(2, task, false, false).by_itself();
                    }
                    let half = victim.half(32);
                    victim.take_into(half, &mut batch);
                    assert_eq!(victim.movable(), 1);
                    let mut queue = dst.lock().unwrap();
                    queue.keep(1, &mut batch).by_itself();
                    assert_eq!(queue.pop(), Some(0));
                    let left = queue.movable();
                    drop(queue);
                    let pile = if broken {
                        Pile::grown(1, left)
                    } else {
                        Pile::behind(1, left)
                    };
                    there.call(&mut there.offer(pile))
                } else {
                    let mut queue = src.lock().unwrap();
                    let queued = queue.give(0, 0, false).unwrap();
                    there.tell(queued.after_unlock(queue)).ok()
                };
                claim.and_then(|wake| there.wake(wake)).is_some()
            });
            let mut nap = Nap {
                own,
                peer,
                publisher: Some(publisher),
                stale: !transfer && broken,
            };
            duty.sleep(&mut places[0], &mut nap);
            if let Some(publisher) = nap.publisher.take() {
                publisher.join().unwrap();
            }
            if transfer {
                assert_eq!(nap.peer.lock().unwrap().pop(), Some(1));
            } else {
                assert_eq!(nap.own.lock().unwrap().pop(), Some(0));
            }
        },
        None,
    );
    println!("{} schedules", count.load(Relaxed));
}

#[test]
fn post_arm_recheck() {
    race(false, false);
}

#[test]
#[should_panic(expected = "work without a ring")]
fn stale_zero_after_arming() {
    race(false, true);
}

#[test]
fn offer_after_selection() {
    race(true, false);
}

#[test]
#[should_panic(expected = "work without a ring")]
fn hidden_singleton_after_selection() {
    race(true, true);
}
