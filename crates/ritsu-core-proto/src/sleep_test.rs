use crate::{
    marks::Me,
    sleep::{Duty, Sleeper},
};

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
