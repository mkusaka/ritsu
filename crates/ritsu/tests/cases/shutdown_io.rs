//! Shutdown observed by timer and socket users, independent of driver ownership.
use ritsu::{time::sleep, LocalExecutor, Runtime};
use std::{
    future::{poll_fn, Future},
    pin::{pin, Pin},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(30);

async fn pending_once(mut future: Pin<&mut impl Future>) {
    poll_fn(|cx| {
        assert!(future.as_mut().poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
}

// Do not start shutdown until the operation has actually registered a wait.
async fn registered<F: Future>(future: F, started: mpsc::Sender<()>) -> F::Output {
    let mut future = pin!(future);
    let mut started = Some(started);
    poll_fn(|cx| {
        let result = future.as_mut().poll(cx);
        if let Some(started) = started.take() {
            assert!(result.is_pending());
            started.send(()).unwrap();
        }
        result
    })
    .await
}

async fn deadline() {
    let delay = Duration::from_millis(2);
    let start = Instant::now();
    sleep(delay).await;
    assert!(start.elapsed() >= delay);
}

#[test]
fn a_local_timer_survives_concurrent_runtime_shutdown() {
    super::bounded(|| {
        let runtime = Runtime::new(1, 1).unwrap();
        let (send, wait) = mpsc::channel();
        let peer = thread::spawn(move || {
            wait.recv_timeout(LIMIT).unwrap();
            runtime.shutdown_timeout(LIMIT).unwrap();
        });
        let local = LocalExecutor::new();
        local.run_until(async {
            let mut timer = ritsu::time::Timer::after(Duration::from_secs(3600));
            pending_once(Pin::new(&mut timer)).await;
            send.send(()).unwrap();
            let delay = Duration::from_millis(2);
            let start = Instant::now();
            timer.set_after(delay);
            timer.await;
            assert!(start.elapsed() >= delay);
        });
        peer.join().unwrap();
        local.run_until(deadline());
    });
}

#[test]
fn shutdown_cancels_a_registered_timer_and_a_new_runtime_serves_deadlines() {
    super::bounded(|| {
        let runtime = Runtime::new(2, 2).unwrap();
        let (send, wait) = mpsc::channel();
        let task = runtime
            .spawn(registered(sleep(Duration::from_secs(3600)), send))
            .unwrap();
        wait.recv_timeout(LIMIT).unwrap();
        runtime
            .block_on(runtime.spawn(deadline()).unwrap())
            .unwrap();
        runtime.shutdown_timeout(LIMIT).unwrap();
        let next = Runtime::new(1, 1).unwrap();
        assert!(next.block_on(task).unwrap_err().is_cancelled());
        next.block_on(next.spawn(deadline()).unwrap()).unwrap();
    });
}

#[cfg(unix)]
#[test]
fn shutdown_ends_a_pending_read_but_not_an_escaped_socket_pair() {
    use ritsu::io::UnixStream;
    super::bounded(|| {
        let runtime = Runtime::new(1, 2).unwrap();
        let (send, wait) = mpsc::channel();
        let (mut reader, mut peer) = runtime.block_on(async { UnixStream::pair().unwrap() });
        let task = runtime
            .spawn(async move { registered(reader.read(&mut [0]), send).await })
            .unwrap();
        wait.recv_timeout(LIMIT).unwrap();
        let (mut a, mut b) = runtime.block_on(async {
            let (a, mut b) = UnixStream::pair().unwrap();
            // Register on the old driver before changing executor.
            let mut byte = [0];
            pending_once(pin!(b.read(&mut byte))).await;
            (a, b)
        });
        runtime.shutdown_timeout(LIMIT).unwrap();
        LocalExecutor::new().run_until(async {
            assert!(task.await.unwrap_err().is_cancelled());
            assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
            let mut byte = [0];
            let (send, wait) = mpsc::channel();
            let writer = thread::spawn(move || {
                wait.recv_timeout(LIMIT).unwrap();
                LocalExecutor::new().run_until(a.write_all(b"x")).unwrap();
            });
            registered(b.read_exact(&mut byte), send).await.unwrap();
            writer.join().unwrap();
            assert_eq!(&byte, b"x");
        });
    });
}
