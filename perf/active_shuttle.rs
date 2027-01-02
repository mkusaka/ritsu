// Loaded as a child of tests/offer_shuttle.rs in the archived candidate.
//
// A worker that keeps up pushes to its own queue and then blocks in its turn. It may leave the
// call to the lookout only while the lookout is in a timed wait. The lookout leaves that wait
// and looks at the queues before it runs a waker, which may block forever.
use super::*;
use shuttle::sync::atomic::{AtomicBool, Ordering::SeqCst};

struct Nap {
    queue: Arc<Mutex<usize>>,
    duty: Arc<Duty>,
    callers: Option<[JoinHandle<bool>; 2]>,
}

impl Sleeper for Nap {
    fn ends(&mut self) -> bool {
        false
    }
    fn has_work(&mut self, _: &mut Me) -> bool {
        false
    }
    fn waits_at(&mut self, _: &mut Me, peer: usize) -> bool {
        let mut queue = self.queue.lock().unwrap();
        if *queue == 0 {
            self.duty.withdraw(Empty::seen(peer, &mut queue));
        }
        *queue != 0
    }
    fn wait(&mut self, _: &mut Me, _: bool, _: bool) {
        let rung = self.callers.take().unwrap().map(|c| c.join().unwrap());
        assert!(rung.contains(&true), "work without a ring");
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

fn call(duty: &Duty) -> bool {
    let claim = duty.call(&mut duty.offer(Pile::behind(1, 1)));
    claim.and_then(|wake| duty.wake(wake)).is_some()
}

fn race(stale_flag: bool) {
    // Exhaustive search does not finish here, so these are random schedules.
    shuttle::check_random(
        move || {
            let (duty, mut places) = Duty::new(2, false);
            let duty = Arc::new(duty);
            let queue = Arc::new(Mutex::new(0));
            let waiting = Arc::new(AtomicBool::new(true));
            let (there, into, flag) = (duty.clone(), queue.clone(), waiting.clone());
            let push = shuttle::thread::spawn(move || {
                // The planted fault reads the flag before the task is in the queue.
                let early = stale_flag.then(|| flag.load(SeqCst));
                *into.lock().unwrap() += 1;
                let need = there.offer(Pile::behind(1, 1));
                if early.unwrap_or_else(|| flag.load(SeqCst)) {
                    return false;
                }
                let claim = there.call(&mut { need });
                claim.and_then(|wake| there.wake(wake)).is_some()
            });
            let (there, from, flag) = (duty.clone(), queue.clone(), waiting);
            let lookout = shuttle::thread::spawn(move || {
                flag.store(false, SeqCst);
                let queued = *from.lock().unwrap() != 0;
                queued && call(&there)
            });
            let mut nap = Nap {
                queue: queue.clone(),
                duty: duty.clone(),
                callers: Some([push, lookout]),
            };
            duty.sleep(&mut places[0], &mut nap);
            if let Some(callers) = nap.callers.take() {
                for caller in callers {
                    caller.join().unwrap();
                }
            }
            assert_eq!(*queue.lock().unwrap(), 1);
        },
        100_000,
    );
}

#[test]
fn a_push_or_the_lookout_calls() {
    race(false);
}

#[test]
#[should_panic(expected = "work without a ring")]
fn a_flag_read_before_publication() {
    race(true);
}
