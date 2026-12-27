//! How late timers fire, and work whose system calls `perf/timer_calls.py` counts.
//!
//!     cargo run --release -p ritsu-core-proto --example timers late
//!     cargo run --release -p ritsu-core-proto --example timers rescue
//!     cargo run --release -p ritsu-core-proto --example timers WORK COUNT
use ritsu_core_proto::{
    net::{TcpListener, TcpStream},
    runtime::{Builder, Runtime, Spawner},
    source::sleep,
};
use std::{
    future::{poll_fn, Future},
    io::{Read, Write},
    net,
    pin::pin,
    sync::mpsc,
    task::Poll,
    thread,
    time::{Duration, Instant},
};

const LONG: Duration = Duration::from_secs(30);

fn main() {
    let mut words = std::env::args().skip(1);
    let work = words.next().expect("late, rescue or the name of some work");
    let runtime = Builder::new(2).build().unwrap();
    if work == "late" {
        return late(&runtime);
    }
    if work == "rescue" {
        return rescue(&runtime);
    }
    let count = words.next().unwrap().parse().unwrap();
    let millisecond = Duration::from_millis(1);
    match &*work {
        "sleep" => {
            let task = runtime.spawn(async move {
                for _ in 0..count {
                    sleep(millisecond).await;
                }
            });
            runtime.block_on(task).unwrap();
        }
        // A thread outside adds the first timer while a worker waits for a later one.
        "outside" => {
            runtime.spawn(sleep(LONG)).detach();
            runtime.block_on(async {
                for _ in 0..count {
                    sleep(millisecond).await;
                }
            });
        }
        // Few of them are the first one when they are added.
        "many" => {
            let tasks: Vec<_> = (0..100)
                .map(|id| {
                    runtime.spawn(async move {
                        for turn in 0..count / 100 {
                            sleep(Duration::from_micros(
                                ((id * 37 + turn * 101) % 100 * 100) as u64,
                            ))
                            .await;
                        }
                    })
                })
                .collect();
            runtime.block_on(async {
                for task in tasks {
                    task.await.unwrap();
                }
            });
        }
        "request" => requests(&runtime, count, None, Duration::ZERO),
        "request-timeout" => requests(&runtime, count, Some(LONG), Duration::ZERO),
        "lone" => requests(&runtime, count, None, 2 * millisecond),
        "lone-timeout" => requests(&runtime, count, Some(LONG), 2 * millisecond),
        _ => panic!("unknown work {work}"),
    }
}

/// One byte there and back. The server gives each read a timeout, which is cancelled.
fn requests(runtime: &Runtime, count: usize, timeout: Option<Duration>, pause: Duration) {
    let (send, address) = mpsc::channel();
    let server = runtime.spawn(async move {
        let mut listener = TcpListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        send.send(listener.local_addr().unwrap()).unwrap();
        let mut stream = listener.accept().await.unwrap();
        while read(&mut stream, timeout).await {
            stream.write_all(&[1]).await.unwrap();
        }
    });
    let mut client = net::TcpStream::connect(address.recv().unwrap()).unwrap();
    client.set_nodelay(true).unwrap();
    for _ in 0..count {
        client.write_all(&[1]).unwrap();
        client.read_exact(&mut [0]).unwrap();
        if !pause.is_zero() {
            thread::sleep(pause);
        }
    }
    drop(client);
    runtime.block_on(server).unwrap();
}

async fn read(stream: &mut TcpStream, timeout: Option<Duration>) -> bool {
    let mut byte = [0];
    let mut reading = pin!(stream.read_exact(&mut byte));
    let Some(timeout) = timeout else {
        return reading.await.is_ok();
    };
    let mut timeout = pin!(sleep(timeout));
    poll_fn(|context| {
        if let Poll::Ready(result) = reading.as_mut().poll(context) {
            return Poll::Ready(result.is_ok());
        }
        timeout.as_mut().poll(context).map(|()| panic!("too slow"))
    })
    .await
}

/// How long a task waits that is queued during a turn that does not end without it. The other
/// worker sleeps, looks once in a millisecond and has no event queue to wait in.
fn rescue(runtime: &Runtime) {
    let mut waits: Vec<_> = (0..1000)
        .map(|round| {
            let (send, wait) = mpsc::channel();
            runtime
                .spawn(async move {
                    // The other one was woken as well, and sleeps by then.
                    thread::sleep(Duration::from_micros(3000 + round % 10 * 100));
                    let begin = Instant::now();
                    let (done, taken) = mpsc::channel();
                    let child = async move { done.send(begin.elapsed()).unwrap() };
                    Spawner::current().unwrap().spawn(child).detach();
                    send.send(taken.recv().unwrap()).unwrap();
                })
                .detach();
            wait.recv().unwrap().as_secs_f64() * 1e3
        })
        .collect();
    waits.sort_by(f64::total_cmp);
    let [median, p99, most] = [500, 990, 999].map(|at| waits[at]);
    println!("A task behind a long turn waits {median:.2} ms at the median, {p99:.2} ms at p99 and {most:.2} ms at most");
}

fn late(runtime: &Runtime) {
    println!("| Wait | Way | Median | p90 | Most |\n| ---: | --- | ---: | ---: | ---: |");
    let task = |wait| runtime.block_on(runtime.spawn(sleep(wait))).unwrap();
    let outside = |wait| runtime.block_on(sleep(wait));
    let kinds: Vec<(&str, &dyn Fn(Duration))> = vec![
        ("task", &task),
        ("thread outside", &outside),
        #[cfg(target_os = "linux")]
        ("ppoll, with the slack of epoll_pwait2", &kernel::ppoll),
        #[cfg(target_os = "linux")]
        ("epoll_wait, in milliseconds", &kernel::epoll_wait),
    ];
    for (micros, rounds) in [
        (100, 500),
        (1000, 500),
        (10_000, 200),
        (100_000, 50),
        (1_000_000, 15),
    ] {
        let wait = Duration::from_micros(micros);
        let mut all = vec![Vec::new(); kinds.len()];
        for _ in 0..rounds {
            for ((_, run), late) in kinds.iter().zip(&mut all) {
                // From a sleep, not from the end of the last one.
                thread::sleep(Duration::from_micros(300));
                let begin = Instant::now();
                run(wait);
                late.push(begin.elapsed().checked_sub(wait).expect("fired early"));
            }
        }
        for ((name, _), late) in kinds.iter().zip(&mut all) {
            late.sort_unstable();
            let at = |share: usize| late[(late.len() - 1) * share / 100].as_secs_f64() * 1e6;
            println!(
                "| {wait:?} | {name} | {:.0} µs | {:.0} µs | {:.0} µs |",
                at(50),
                at(90),
                at(100)
            );
        }
    }
}

/// The calls alone, without a runtime.
#[cfg(target_os = "linux")]
mod kernel {
    use rustix::event::{epoll, poll, Timespec};
    use std::time::Duration;

    pub fn ppoll(wait: Duration) {
        poll(&mut [], Some(&Timespec::try_from(wait).unwrap())).unwrap();
    }

    pub fn epoll_wait(wait: Duration) {
        let queue = epoll::create(epoll::CreateFlags::CLOEXEC).unwrap();
        let mut events = Vec::with_capacity(1);
        let events = rustix::buffer::spare_capacity(&mut events);
        epoll::wait(&queue, events, Some(&Timespec::try_from(wait).unwrap())).unwrap();
    }
}
