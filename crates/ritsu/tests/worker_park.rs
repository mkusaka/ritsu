use ritsu::{channel::oneshot, io::IoDriver, Runtime};
use std::{
    future::Future,
    sync::{mpsc, Arc, Mutex},
    task::{Context, Wake, Waker},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(20);

#[test]
fn a_blocking_admission_waker_does_not_strand_another_task() {
    struct Block(mpsc::Sender<()>, Mutex<Option<mpsc::Receiver<()>>>);
    impl Wake for Block {
        fn wake(self: Arc<Self>) {
            let wait = self.1.lock().unwrap().take();
            if let Some(wait) = wait {
                self.0.send(()).unwrap();
                wait.recv_timeout(LIMIT).unwrap();
            }
        }
    }
    for mode in [IoDriver::ReactorThread, IoDriver::Worker] {
        let runtime = Runtime::builder()
            .workers(2)
            .capacity(1)
            .io_driver(mode)
            .build()
            .unwrap();
        let (end, first) = oneshot::channel::<()>();
        let first = runtime.spawn(first).unwrap();
        let (wake, second) = oneshot::channel::<()>();
        let (progress, progressed) = mpsc::channel();
        let second = runtime
            .spawn(async move {
                second.await.unwrap();
                progress.send(()).unwrap();
            })
            .unwrap();
        let (enter, entered) = mpsc::channel();
        let (unblock, gate) = mpsc::channel();
        let waker = Waker::from(Arc::new(Block(enter, Mutex::new(Some(gate)))));
        let mut waiting = Box::pin(runtime.spawn_wait(async {}));
        assert!(waiting
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        end.send(()).unwrap();
        entered.recv_timeout(LIMIT).unwrap();
        wake.send(()).unwrap();
        let observed = progressed.recv_timeout(LIMIT);
        unblock.send(()).unwrap();
        observed.unwrap();
        runtime.block_on(first).unwrap().unwrap();
        runtime.block_on(second).unwrap();
        drop(waiting);
        assert_eq!(
            runtime.block_on(runtime.spawn(async { 42 }).unwrap()),
            Ok(42)
        );
    }
}
