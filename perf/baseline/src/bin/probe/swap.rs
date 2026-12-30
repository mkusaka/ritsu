use std::{
    future::{pending, poll_fn, Future},
    io::Read,
    net::{TcpListener, TcpStream},
    sync::mpsc::{channel, Sender},
    task::Poll,
    time::{Duration, Instant},
};

pub const LIMIT: Duration = Duration::from_secs(2);
pub const FAR: Duration = Duration::from_secs(3600);

pub fn idle(count: usize, spawn: impl Fn(TcpStream, Sender<()>)) -> Vec<TcpStream> {
    let listener = TcpListener::bind(super::any_port()).unwrap();
    let mut peers = Vec::with_capacity(count);
    let (ready, wait) = channel();
    for _ in 0..count {
        peers.push(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
        let (socket, _) = listener.accept().unwrap();
        socket.set_nonblocking(true).unwrap();
        spawn(socket, ready.clone());
    }
    drop(ready);
    for _ in 0..count {
        wait.recv_timeout(LIMIT).unwrap();
    }
    println!("ready {count}");
    assert_eq!(std::io::stdin().read(&mut [0]).unwrap(), 0);
    peers
}

pub async fn idle_wait(read: impl Future, timer: impl Future, ready: Sender<()>) {
    let (mut read, mut timer) = (std::pin::pin!(read), std::pin::pin!(timer));
    let mut ready = Some(ready);
    poll_fn(|cx| {
        assert!(
            read.as_mut().poll(cx).is_pending(),
            "idle socket became ready"
        );
        assert!(timer.as_mut().poll(cx).is_pending(), "far timer fired");
        if let Some(ready) = ready.take() {
            ready.send(()).unwrap();
        }
        Poll::<()>::Pending
    })
    .await;
}

struct Finished(Sender<()>);

impl Drop for Finished {
    fn drop(&mut self) {
        self.0.send(()).unwrap();
    }
}

pub type Job = std::pin::Pin<Box<dyn Future<Output = ()> + Send>>;

pub fn lifecycle<R>(
    count: usize,
    timed: bool,
    build: impl Fn() -> R,
    spawn: impl Fn(&R, Job),
    shutdown: impl Fn(R),
) {
    for _ in 0..count {
        let (ready, wait) = channel();
        let (dropped, finished) = channel();
        let job = Box::pin(async move {
            let _finished = Finished(dropped);
            ready.send(()).unwrap();
            pending().await
        });
        let start = timed.then(Instant::now);
        let runtime = build();
        spawn(&runtime, job);
        wait.recv_timeout(LIMIT).unwrap();
        let stopping = timed.then(Instant::now);
        shutdown(runtime);
        let stop = stopping.map(|time| time.elapsed());
        // In particular, Tokio's bounded shutdown can return without finishing.
        finished.try_recv().unwrap();
        assert!(finished.try_recv().is_err());
        if let (Some(start), Some(stopping), Some(stop)) = (start, stopping, stop) {
            println!(
                "cycle {} {}",
                (stopping - start).as_nanos(),
                stop.as_nanos()
            );
        }
    }
    println!("done {count}");
}
