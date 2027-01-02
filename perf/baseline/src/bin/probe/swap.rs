use std::{
    future::{pending, poll_fn, Future},
    io::Read,
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc::{channel, Sender},
        Arc,
    },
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

const TURN: Duration = Duration::from_micros(100);
const BLOCK: Duration = Duration::from_millis(50);

/// What a wait is made of besides the clock: the throttled time of the cgroup, in µs, and the
/// finished turns of the computing task.
struct Marks {
    stat: Option<PathBuf>,
    turns: AtomicU64,
    stop: AtomicBool,
}

impl Marks {
    fn read(&self) -> (u64, u64) {
        let throttled = self.stat.as_ref().map_or(0, |path| {
            let text = std::fs::read_to_string(path).unwrap();
            let mut lines = text.lines();
            let value = lines.find_map(|line| line.strip_prefix("throttled_usec "));
            value.unwrap().parse().unwrap()
        });
        (throttled, self.turns.load(Relaxed))
    }
}

pub type Job = std::pin::Pin<Box<dyn Future<Output = ()> + Send>>;

// The callback forwards one task, then stalls before returning to the driver.
#[cfg(feature = "proto")]
async fn forwarded(marks: Arc<Marks>) -> (Duration, u64, u64) {
    use std::task::{Context, Wake, Waker};
    struct Forward(Waker, Arc<Marks>, Sender<(Instant, (u64, u64))>);
    impl Wake for Forward {
        fn wake(self: Arc<Self>) {
            let before = self.1.read();
            self.2.send((Instant::now(), before)).unwrap();
            self.0.wake_by_ref();
            std::thread::sleep(BLOCK);
        }
    }
    let (send, receive) = channel();
    let mut timer = std::pin::pin!(ritsu_core_proto::source::sleep(Duration::from_millis(5)));
    let seen = marks.clone();
    let (start, before) = poll_fn(move |cx| {
        if let Ok(sample) = receive.try_recv() {
            return Poll::Ready(sample);
        }
        let waker = Waker::from(Arc::new(Forward(
            cx.waker().clone(),
            seen.clone(),
            send.clone(),
        )));
        assert!(timer
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        Poll::Pending
    })
    .await;
    let wait = start.elapsed();
    let after = marks.read();
    (wait, after.0 - before.0, after.1 - before.1)
}

// Timestamp the foreign wake, not a resumption of the deliberately blocked worker.
#[cfg(feature = "proto")]
fn held_event(socket: bool, marks: Arc<Marks>) -> (Duration, u64, u64) {
    use std::task::{Context, Wake, Waker};
    struct Record(Arc<Marks>, Sender<(Instant, (u64, u64))>);
    impl Wake for Record {
        fn wake(self: Arc<Self>) {
            let _ = self.1.send((Instant::now(), self.0.read()));
        }
    }
    let (send, receive) = channel();
    let waker = Waker::from(Arc::new(Record(marks.clone(), send)));
    let mut cx = Context::from_waker(&waker);
    let observed = || {
        receive
            .try_recv()
            .expect("no event while the poll was held")
    };
    let (start, before, (at, after)) = if socket {
        let listener = ritsu_core_proto::net::TcpListener::bind(super::any_port()).unwrap();
        let mut accept = std::pin::pin!(listener.accept());
        assert!(accept.as_mut().poll(&mut cx).is_pending());
        let before = marks.read();
        let start = Instant::now();
        let _peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        std::thread::sleep(BLOCK);
        (start, before, observed())
    } else {
        let delay = Duration::from_millis(1);
        let before = marks.read();
        let start = Instant::now() + delay;
        let mut timer = std::pin::pin!(ritsu_core_proto::source::sleep(delay));
        assert!(timer.as_mut().poll(&mut cx).is_pending());
        std::thread::sleep(BLOCK);
        (start, before, observed())
    };
    assert!(at >= start);
    (
        at.duration_since(start),
        after.0 - before.0,
        after.1 - before.1,
    )
}

/// How long a short task waits that a turn spawns before it blocks its thread, while another task
/// computes. Prints a line for each: the wait in ns, the throttled µs and the computing turns in
/// it. The last line has the short tasks that never ran, all turns, and the ns and the throttled µs
/// of the whole sample.
pub fn help(
    count: usize,
    work: &str,
    start: impl Fn(Job),
    spawn: fn(Job),
    pause: fn(Duration) -> Job,
    turn: fn() -> Job,
) {
    let marks = Arc::new(Marks {
        stat: std::env::var_os("HELP_CPU_STAT").map(PathBuf::from),
        turns: AtomicU64::new(0),
        stop: AtomicBool::new(false),
    });
    let (begun, before) = (Instant::now(), marks.read().0);
    // A server always has a timer or a socket. A worker without any reads its clock less often.
    if work != "help-bare" {
        start(pause(FAR));
    }
    #[cfg(feature = "proto")]
    let event = match work {
        "held-socket" => Some(true),
        "held-timer" => Some(false),
        _ => None,
    };
    #[cfg(feature = "proto")]
    let forward = work == "held-forward";
    let (stopped, computed) = channel();
    let seen = marks.clone();
    start(Box::pin(async move {
        while !seen.stop.load(Relaxed) {
            let start = Instant::now();
            while start.elapsed() < TURN {
                std::hint::spin_loop();
            }
            seen.turns.fetch_add(1, Relaxed);
            turn().await;
        }
        stopped.send(()).unwrap();
    }));
    let ((ran, waits), (last, blocked)) = (channel(), channel());
    let seen = marks.clone();
    start(Box::pin(async move {
        for round in 0..count as u64 {
            pause(Duration::from_millis(round % 7)).await;
            let (ran, seen) = (ran.clone(), seen.clone());
            #[cfg(feature = "proto")]
            if forward {
                ran.send(forwarded(seen).await).unwrap();
                pause(2 * BLOCK).await;
                continue;
            }
            #[cfg(feature = "proto")]
            if let Some(socket) = event {
                ran.send(held_event(socket, seen)).unwrap();
                continue;
            }
            let (throttled, turns) = seen.read();
            let ready = Instant::now();
            spawn(Box::pin(async move {
                let wait = ready.elapsed();
                let now = seen.read();
                ran.send((wait, now.0 - throttled, now.1 - turns)).unwrap();
            }));
            std::thread::sleep(BLOCK);
        }
        last.send(()).unwrap();
    }));
    // Ten times the blocks, for a throttled and slow machine. After it, what did not run is lost.
    let _ = blocked.recv_timeout(10 * BLOCK * count as u32);
    let seen: Vec<_> = (0..count)
        .map_while(|_| waits.recv_timeout(LIMIT).ok())
        .collect();
    let (time, (throttled, turns)) = (begun.elapsed(), marks.read());
    for (wait, throttled, turns) in &seen {
        println!("{} {throttled} {turns}", wait.as_nanos());
    }
    let (lost, throttled) = (count - seen.len(), throttled - before);
    println!("{lost} {turns} {} {throttled}", time.as_nanos());
    if lost > 0 {
        // A runtime that lost a task may not shut down either.
        std::process::exit(0);
    }
    marks.stop.store(true, Relaxed);
    computed.recv_timeout(LIMIT).unwrap();
}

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
