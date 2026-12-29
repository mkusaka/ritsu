//! A worker can only park in its own queue. A caller clears the bit before
//! ringing; the worker checks it under the fetch gate before waiting.
use crate::{
    marks::{Attend, Empty, Me, Pile, Queued, Wake},
    sys::sync::atomic::{AtomicU64, Ordering::SeqCst},
};

pub(crate) trait Sleeper {
    fn ends(&mut self) -> bool;
    fn has_work(&mut self, me: &mut Me) -> bool;
    fn waits_at(&mut self, me: &mut Me, peer: usize) -> bool;
    fn wait(&mut self, me: &mut Me);
    fn awake(&mut self);
}
#[cfg(all(test, not(ritsu_model)))]
#[test]
fn retiring_worker_is_visible_before_a_blocking_waker() {
    use std::{sync::mpsc, task::Wake, time::Duration};
    const LIMIT: Duration = Duration::from_secs(10);
    struct Block(mpsc::Sender<()>, std::sync::Mutex<mpsc::Receiver<()>>);
    impl Wake for Block {
        fn wake(self: std::sync::Arc<Self>) {
            self.0.send(()).unwrap();
            self.1.lock().unwrap().recv_timeout(LIMIT).unwrap();
        }
    }
    struct Retiring(std::task::Waker);
    impl Sleeper for Retiring {
        fn ends(&mut self) -> bool {
            unreachable!()
        }
        fn has_work(&mut self, _: &mut Me) -> bool {
            false
        }
        fn waits_at(&mut self, _: &mut Me, _: usize) -> bool {
            unreachable!()
        }
        fn wait(&mut self, _: &mut Me) {}
        fn awake(&mut self) {
            self.0.wake_by_ref();
        }
    }
    let (duty, mut places) = Duty::new(1);
    let (entered, wait) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let mut sleeper = Retiring(std::sync::Arc::new(Block(entered, gate.into())).into());
    std::thread::scope(|scope| {
        scope.spawn(|| duty.sleep(&mut places[0], &mut sleeper, true));
        wait.recv_timeout(LIMIT).unwrap();
        let asleep = duty.is_asleep(0);
        release.send(()).unwrap();
        assert!(!asleep);
    });
}

#[derive(Default)]
pub(crate) struct Duty {
    asleep: AtomicU64,
    offered: AtomicU64,
    searching: AtomicU64,
}
impl Duty {
    pub(crate) fn new(workers: usize) -> (Self, Vec<Me>) {
        (Self::default(), (0..workers).map(Me).collect())
    }
    pub(crate) fn sleep(&self, me: &mut Me, sleeper: &mut impl Sleeper, ending: bool) {
        let bit = 1 << me.worker();
        self.asleep.fetch_or(bit, SeqCst);
        self.found(me);
        if (ending || !sleeper.ends())
            && !sleeper.has_work(me)
            && (ending || !self.others_wait(me, sleeper))
        {
            sleeper.wait(me);
        }
        self.asleep.fetch_and(!bit, SeqCst);
        // Also on a failed park. No user callback before this point.
        sleeper.awake();
    }
    fn others_wait(&self, me: &mut Me, sleeper: &mut impl Sleeper) -> bool {
        let mut peers = self.offers(me);
        while peers != 0 {
            if sleeper.waits_at(me, peers.trailing_zeros() as usize) {
                return true;
            }
            peers &= peers - 1;
        }
        false
    }
    pub(crate) fn tell(&self, queued: Queued) -> Result<Wake, ()> {
        self.notify(queued.0).ok_or(())
    }
    pub(crate) fn notify(&self, worker: usize) -> Option<Wake> {
        let bit = 1 << worker;
        (self.asleep.fetch_and(!bit, SeqCst) & bit != 0).then_some(Wake { worker })
    }
    pub(crate) fn is_asleep(&self, worker: usize) -> bool {
        self.sleepers() & (1 << worker) != 0
    }
    pub(crate) fn sleepers(&self) -> u64 {
        self.asleep.load(SeqCst)
    }
    pub(crate) fn offer(&self, pile: Pile) -> Option<Attend> {
        if !pile.spare {
            return None;
        }
        let bit = 1 << pile.worker;
        if self.offered.load(SeqCst) & bit == 0 {
            self.offered.fetch_or(bit, SeqCst);
            #[cfg(feature = "counters")]
            crate::metrics::add(18, 1);
        }
        Some(Attend)
    }
    pub(crate) fn withdraw(&self, empty: Empty<'_>) {
        let bit = 1 << empty.0;
        if self.offered.load(SeqCst) & bit != 0 {
            self.offered.fetch_and(!bit, SeqCst);
            #[cfg(feature = "counters")]
            crate::metrics::add(19, 1);
        }
    }
    pub(crate) fn offers(&self, me: &Me) -> u64 {
        self.offered.load(SeqCst) & !(1 << me.worker())
    }
    pub(crate) fn call(&self, _by: &mut Option<Attend>) -> Option<Wake> {
        if self.searching.load(SeqCst) != 0 {
            return None;
        }
        loop {
            let sleepers = self.sleepers();
            if sleepers == 0 {
                return None;
            }
            let worker = sleepers.trailing_zeros() as usize;
            // Mark before clearing the sleeper bit: otherwise a worker could
            // wake and go back to sleep with a search still outstanding.
            self.searching.fetch_or(1 << worker, SeqCst);
            if let Some(call) = self.notify(worker) {
                return Some(call);
            }
            self.searching.fetch_and(!(1 << worker), SeqCst);
        }
    }
    pub(crate) fn found(&self, me: &Me) {
        let bit = 1 << me.worker();
        if self.searching.load(SeqCst) & bit != 0 {
            self.searching.fetch_and(!bit, SeqCst);
        }
    }
    #[cfg(any(ritsu_model, feature = "diagnostics"))]
    pub(crate) fn describe_seat(&self, worker: usize) -> String {
        format!("asleep={}", self.is_asleep(worker))
    }
    #[cfg(any(ritsu_model, feature = "diagnostics"))]
    pub(crate) fn describe(&self) -> String {
        format!(
            "sleepers={:#x}, offers={:#x}, searching={:#x}",
            self.sleepers(),
            self.offered.load(SeqCst),
            self.searching.load(SeqCst)
        )
    }
}
