//! Present core only: a worker that shutdown has given up on polls no other task, even if it was
//! stuck in a callback of its own driver.
#![cfg(any(target_os = "linux", target_os = "macos"))]
use ritsu::{
    io::{Async, IoDriver, PollState},
    runtime::{RemoteTask, Spawner},
    time::Timer,
    LocalExecutor, Runtime,
};
use std::{
    any::Any,
    future::{pending, Future},
    io::{Read, Write},
    os::unix::net::UnixStream,
    pin::Pin,
    sync::{mpsc, Arc, Mutex},
    task::{Context, Wake, Waker},
    thread,
    time::Duration,
};
const LIMIT: Duration = Duration::from_secs(60);

/// Blocks its worker until the test releases it.
struct Pause {
    owner: thread::ThreadId,
    // Whether the worker itself runs the callback.
    entered: mpsc::Sender<bool>,
    resume: Mutex<mpsc::Receiver<()>>,
}
impl Wake for Pause {
    fn wake(self: Arc<Self>) {
        let own = thread::current().id() == self.owner;
        let _ = self.entered.send(own);
        if own {
            let _ = self.resume.lock().unwrap().recv_timeout(LIMIT);
        }
    }
}

/// What the callback waits for. Kept until the end of the test.
type Source = Box<dyn Any + Send>;

/// Returns None if a slow machine was too late to register it.
fn arm(socket: bool, waker: &Waker) -> Option<Source> {
    let mut cx = Context::from_waker(waker);
    if socket {
        let (a, mut b) = UnixStream::pair().unwrap();
        let (a, mut state) = (Async::new(a).unwrap(), PollState::new());
        let wait = a.poll_read_with(&mut state, &mut cx, |mut s| s.read(&mut [0]));
        assert!(wait.is_pending());
        b.write_all(b"x").unwrap();
        Some(Box::new((a, state, b)))
    } else {
        let mut timer = Timer::after(Duration::from_millis(1));
        let wait = Pin::new(&mut timer).poll(&mut cx);
        wait.is_pending().then(|| Box::new(timer) as Source)
    }
}

type Next = (Option<Source>, RemoteTask<()>);

/// Runs on the worker after the look of its own turn. It submits the next task
/// and takes longer than the owner may go without a look, so the look after
/// the admission of that task finds the event.
struct Slow {
    socket: bool,
    spawner: Spawner,
    pause: Option<(mpsc::Sender<bool>, mpsc::Receiver<()>)>,
    next: mpsc::Sender<Next>,
}
impl Drop for Slow {
    fn drop(&mut self) {
        let (entered, resume) = self.pause.take().unwrap();
        let waker = Waker::from(Arc::new(Pause {
            owner: thread::current().id(),
            entered,
            resume: Mutex::new(resume),
        }));
        let source = arm(self.socket, &waker);
        let task = self.spawner.spawn(async {}).map_err(|e| e.kind());
        self.next.send((source, task.unwrap())).unwrap();
        thread::sleep(Duration::from_millis(2));
    }
}

/// Returns false if the callback did not run on the worker.
fn callback_after_an_admission(socket: bool) -> bool {
    let runtime = Runtime::builder()
        .workers(1)
        .capacity(4)
        .io_driver(IoDriver::Worker)
        .build()
        .unwrap();
    assert_eq!(runtime.polling_workers(), 1);
    let (entered, inside) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let (send, next) = mpsc::channel();
    let (started, running) = mpsc::channel();
    let slow = Slow {
        socket,
        spawner: runtime.spawner(),
        pause: Some((entered, resume)),
        next: send,
    };
    let first = runtime.spawn(async move {
        let _slow = slow;
        started.send(()).unwrap();
        pending::<()>().await
    });
    let first = first.map_err(|e| e.kind()).unwrap();
    running.recv_timeout(LIMIT).unwrap();
    first.abort();
    let (source, task) = next.recv_timeout(LIMIT).unwrap();
    // The reactor thread helps a worker that is stuck for more than 10 ms.
    if source.is_none() || !inside.recv_timeout(LIMIT).unwrap() {
        return false;
    }
    let error = runtime.shutdown_timeout(Duration::ZERO).unwrap_err();
    assert_eq!(error.workers().len(), 1);
    release.send(()).unwrap();
    let result = LocalExecutor::new()
        .run_until(ritsu::time::timeout(LIMIT, task))
        .expect("the worker did not stop");
    assert!(
        result.is_err_and(|e| e.is_cancelled()),
        "a task was polled after the worker was given up"
    );
    true
}

#[test]
fn a_blocking_callback_after_an_admission_starts_no_other_poll() {
    for socket in [false, true] {
        assert!(
            (0..200).any(|_| callback_after_an_admission(socket)),
            "the worker never ran the callback itself"
        );
    }
}
