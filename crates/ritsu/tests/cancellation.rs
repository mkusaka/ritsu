use ritsu::{sync::CancellationToken, LocalExecutor};
use std::{
    future::Future,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Barrier,
    },
    task::{Context, Wake, Waker},
    thread,
};

struct Observer {
    token: CancellationToken,
    calls: AtomicUsize,
    panic: bool,
}
impl Wake for Observer {
    fn wake(self: Arc<Self>) {
        assert!(self.token.is_cancelled());
        assert!(!self.token.cancel());
        LocalExecutor::new().run_until(self.token.cancelled());
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert!(!self.panic, "observer panic");
    }
}

fn observer(token: &CancellationToken, panic: bool) -> Arc<Observer> {
    Arc::new(Observer {
        token: token.clone(),
        calls: AtomicUsize::new(0),
        panic,
    })
}

#[test]
fn repoll_replaces_observer_and_drop_unregisters_before_broadcast() {
    let token = CancellationToken::new();
    let first = observer(&token, false);
    let second = observer(&token, false);
    let w = Waker::from(first.clone());
    let later = Waker::from(second.clone());
    let mut task = std::pin::pin!(token.cancelled());
    assert!(task
        .as_mut()
        .poll(&mut Context::from_waker(&w))
        .is_pending());
    assert!(task
        .as_mut()
        .poll(&mut Context::from_waker(&w))
        .is_pending());
    assert!(task
        .as_mut()
        .poll(&mut Context::from_waker(&later))
        .is_pending());
    {
        let mut abandoned = std::pin::pin!(token.cancelled());
        assert!(abandoned
            .as_mut()
            .poll(&mut Context::from_waker(&w))
            .is_pending());
    }
    assert!(token.cancel());
    assert_eq!(first.calls.load(Ordering::SeqCst), 0);
    assert_eq!(second.calls.load(Ordering::SeqCst), 1);
    assert!(task.as_mut().poll(&mut Context::from_waker(&w)).is_ready());
    assert_eq!(Arc::strong_count(&first), 2);
    assert_eq!(Arc::strong_count(&second), 2);
}

#[test]
fn unwinding_reentrant_observer_does_not_strand_other_listeners() {
    let token = CancellationToken::new();
    let first = observer(&token, true);
    let second = observer(&token, false);
    let w = Waker::from(first.clone());
    let later = Waker::from(second.clone());
    let mut a = std::pin::pin!(token.cancelled());
    let mut b = std::pin::pin!(token.cancelled());
    assert!(a.as_mut().poll(&mut Context::from_waker(&w)).is_pending());
    assert!(b
        .as_mut()
        .poll(&mut Context::from_waker(&later))
        .is_pending());
    let failure = std::panic::catch_unwind(|| token.cancel());
    assert!(failure.is_err());
    assert_eq!(first.calls.load(Ordering::SeqCst), 1);
    assert_eq!(second.calls.load(Ordering::SeqCst), 1);
    assert!(a.as_mut().poll(&mut Context::from_waker(&w)).is_ready());
    assert!(b.as_mut().poll(&mut Context::from_waker(&later)).is_ready());
}

#[test]
fn concurrent_cancel_has_one_winner_and_one_notification() {
    let token = CancellationToken::new();
    let signal = observer(&token, false);
    let w = Waker::from(signal.clone());
    let mut task = std::pin::pin!(token.cancelled());
    assert!(task
        .as_mut()
        .poll(&mut Context::from_waker(&w))
        .is_pending());
    let gate = Barrier::new(4);
    let count = thread::scope(|scope| {
        let racers: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    gate.wait();
                    token.cancel()
                })
            })
            .collect();
        racers
            .into_iter()
            .map(|t| t.join().unwrap() as usize)
            .sum::<usize>()
    });
    assert_eq!(count, 1);
    assert_eq!(signal.calls.load(Ordering::SeqCst), 1);
    assert!(task.as_mut().poll(&mut Context::from_waker(&w)).is_ready());
}

#[test]
fn detached_batch_can_be_observed_before_its_callback_turn() {
    use std::{sync::mpsc, time::Duration};
    struct Gate(mpsc::Sender<()>, Arc<Barrier>);
    impl Wake for Gate {
        fn wake(self: Arc<Self>) {
            self.0.send(()).unwrap();
            self.1.wait();
        }
    }
    let token = CancellationToken::new();
    let (started, wait) = mpsc::channel();
    let gate = Arc::new(Barrier::new(2));
    let first = Waker::from(Arc::new(Gate(started, gate.clone())));
    let signal = observer(&token, false);
    let later = Waker::from(signal.clone());
    let mut a = std::pin::pin!(token.cancelled());
    let mut b = std::pin::pin!(token.cancelled());
    assert!(a
        .as_mut()
        .poll(&mut Context::from_waker(&first))
        .is_pending());
    assert!(b
        .as_mut()
        .poll(&mut Context::from_waker(&later))
        .is_pending());
    let writer = token.clone();
    let task = thread::spawn(move || writer.cancel());
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(signal.calls.load(Ordering::Acquire), 0);
    assert!(!token.cancel());
    assert!(b.as_mut().poll(&mut Context::from_waker(&later)).is_ready());
    assert_eq!(signal.calls.load(Ordering::Acquire), 0);
    gate.wait();
    assert!(task.join().unwrap());
    assert_eq!(signal.calls.load(Ordering::Acquire), 1);
    assert!(a.as_mut().poll(&mut Context::from_waker(&first)).is_ready());
}
