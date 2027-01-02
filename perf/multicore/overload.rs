//! Open-loop overload, either one request per connection or direct CPU dispatch.
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
#[path = "../lse-probe.rs"]
mod lse_probe;
mod overload_cpu;
use ritsu_core_proto as proto;
use std::{
    future::Future,
    io::{self, BufRead, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

static SOURCES: AtomicUsize = AtomicUsize::new(0);
static TIMERS: AtomicUsize = AtomicUsize::new(0);
struct Live(&'static AtomicUsize);
impl Live {
    fn new(count: &'static AtomicUsize) -> Self {
        count.fetch_add(1, Relaxed);
        Self(count)
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Relaxed);
    }
}

// A refused future is dropped without a first poll. The peer waits for
// admission before writing so closing after B won't reset unread data.
struct Pending(Option<TcpStream>);
impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(socket) = &mut self.0 {
            let _ = socket.write_all(b"B");
        }
    }
}

enum Socket {
    New(proto::net::TcpStream),
    Present(ritsu::io::TcpStream),
    Tokio(tokio::net::TcpStream),
}
impl Socket {
    async fn read(&mut self) -> io::Result<u8> {
        let mut b = [0];
        match self {
            Self::New(s) => s.read_exact(&mut b).await?,
            Self::Present(s) => s.read_exact(&mut b).await?,
            Self::Tokio(s) => {
                s.read_exact(&mut b).await?;
            }
        }
        Ok(b[0])
    }
    async fn send(&mut self, b: &[u8]) -> io::Result<()> {
        match self {
            Self::New(s) => s.write_all(b).await,
            Self::Present(s) => s.write_all(b).await,
            Self::Tokio(s) => s.write_all(b).await,
        }
    }
}

async fn serve<F: Future<Output = ()>>(
    mut pending: Pending,
    open: fn(TcpStream) -> io::Result<Socket>,
    sleep: fn(Duration) -> F,
) -> io::Result<()> {
    let _source = Live::new(&SOURCES);
    let mut s = open(pending.0.take().unwrap())?;
    s.send(b"A").await?;
    let op = s.read().await?;
    let delay = |ms| async move {
        let _timer = Live::new(&TIMERS);
        sleep(Duration::from_millis(ms)).await;
    };
    if op == b'N' {
        delay(50).await;
        return s.send(b"O").await;
    }
    // Incomplete body. Either EOF cancels the timer or the deadline
    // cancels a registered socket read.
    let expired = smol::future::or(
        // Poll the timer first, even when EOF is already readable.
        async {
            delay(25).await;
            true
        },
        async {
            let _ = s.read().await;
            false
        },
    )
    .await;
    if expired {
        s.send(b"T").await?;
    }
    Ok(())
}

fn run(
    listener: TcpListener,
    start: impl Fn(Pending) + Send + 'static,
    counts: impl Fn() -> [usize; 4],
) {
    println!("{}", listener.local_addr().unwrap().port());
    std::thread::spawn(move || {
        for peer in listener.incoming() {
            let socket = peer.unwrap();
            socket.set_nonblocking(true).unwrap();
            start(Pending(Some(socket)));
        }
    });
    for line in io::stdin().lock().lines() {
        if line.unwrap() == "stop" {
            break;
        }
        let [tasks, places, sources, timers] = counts();
        println!(
            "{tasks} {places} {sources} {timers} {} {}",
            SOURCES.load(Relaxed),
            TIMERS.load(Relaxed)
        );
    }
}

fn main() {
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    if std::env::args().nth(1).as_deref() == Some("--lse-receipt") {
        lse_probe::run();
        return;
    }
    let mut args = std::env::args().skip(1);
    let arm = args.next().unwrap();
    let workers: usize = args.next().unwrap().parse().unwrap();
    if let Some(client) = args.next() {
        assert_eq!(workers, 1);
        return overload_cpu::run(&arm, &client, args.next().unwrap().parse().unwrap());
    }
    let limit = 8 * workers;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    match arm.as_str() {
        "new" => {
            let rt = proto::runtime::Builder::new(workers)
                .limit(limit)
                .build()
                .unwrap();
            let sp = rt.spawner();
            run(
                listener,
                move |p| {
                    sp.spawn(serve(
                        p,
                        |s| proto::net::TcpStream::from_std(s).map(Socket::New),
                        proto::source::sleep,
                    ))
                    .detach()
                },
                || {
                    let i = rt.spawner().inventory();
                    [i.tasks, i.places, i.sources, i.timers]
                },
            );
        }
        "present" => {
            let rt = ritsu::runtime::Runtime::new(workers, 8).unwrap();
            let sp = rt.spawner();
            run(
                listener,
                move |p| {
                    if let Ok(task) = sp.spawn(serve(
                        p,
                        |s| ritsu::io::TcpStream::from_std(s).map(Socket::Present),
                        ritsu::time::sleep,
                    )) {
                        task.detach();
                    }
                },
                || {
                    let n = rt.outstanding_tasks();
                    [n, n, SOURCES.load(Relaxed), TIMERS.load(Relaxed)]
                },
            );
        }
        "tokio" => {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(workers)
                .enable_all()
                .build()
                .unwrap();
            let slots = Arc::new(tokio::sync::Semaphore::new(limit));
            let permits = slots.clone();
            let sp = rt.handle().clone();
            run(
                listener,
                move |p| {
                    if let Ok(permit) = permits.clone().try_acquire_owned() {
                        sp.spawn(async move {
                            let _permit = permit;
                            serve(
                                p,
                                |s| tokio::net::TcpStream::from_std(s).map(Socket::Tokio),
                                tokio::time::sleep,
                            )
                            .await
                        });
                    }
                },
                || {
                    [
                        rt.metrics().num_alive_tasks(),
                        limit - slots.available_permits(),
                        SOURCES.load(Relaxed),
                        TIMERS.load(Relaxed),
                    ]
                },
            );
        }
        _ => panic!("unknown arm"),
    }
}
