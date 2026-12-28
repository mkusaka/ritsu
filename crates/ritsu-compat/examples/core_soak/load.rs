//! The load. `super::core` names the core that it runs on.
use super::core::{
    accept, connect, is_cancelled, scopes, sleep, spawn_local, Core, Held, Spawn, Task, TcpListener,
};
use crate::{
    tls,
    watch::{descriptors, resident_kib, Watch, GROWTH_KIB},
    Options,
};
use ritsu::{
    blocking,
    future::{either, Either},
    io::{AsyncRead, AsyncWrite},
    sync::CancellationToken,
    time::{RandomSource, SplitMix64},
};
use ritsu_http::{
    proto::{Headers, Method, Status},
    ClientConnection, ConnectionConfig, Exchange, Response, ServerConfig, ServerConnection,
};
use ritsu_tls::{Acceptor, Connector};
use ritsu_ws::{
    handshake::{ClientRequest, ServerOptions},
    CloseCode, CloseFrame, Config, Message,
};
use std::{
    future::{pending, Future},
    net::SocketAddr,
    pin::Pin,
    process::exit,
    sync::{atomic::Ordering::Relaxed, Arc},
    task::{Context, Poll, Waker},
    thread,
    time::{Duration, Instant},
};

/// Larger than one TLS record and than the buffers of a socket on loopback.
const LARGEST: u64 = 300_000;
const SETTLE: Duration = Duration::from_secs(30);

/// What every client needs. A copy has its own numbers.
struct Client {
    spawn: Spawn,
    watch: Arc<Watch>,
    connector: Arc<Connector>,
    https: SocketAddr,
    websocket: SocketAddr,
    random: SplitMix64,
    plant: String,
}

impl Client {
    fn below(&mut self, limit: u64) -> u64 {
        self.random.next_u64() % limit
    }

    fn body(&mut self) -> Vec<u8> {
        let size = match self.below(4) {
            0 => self.below(LARGEST),
            _ => self.below(4000),
        };
        let first = self.below(251);
        (first..first + size).map(|n| (n % 251) as u8).collect()
    }

    async fn https(&mut self, requests: u64) {
        let stream = connect(self.https).await.unwrap().into_split();
        let stream = self.connector.connect(tls::name("localhost"), stream);
        let mut client = ClientConnection::new(stream.await.unwrap(), ConnectionConfig::default());
        let mut headers = Headers::new();
        headers.append("Host", "localhost").unwrap();
        for _ in 0..requests {
            let body = self.body();
            let head = client.send(&Method::Post, "/", &headers, body.clone());
            assert_eq!(head.await.unwrap().status, Status::OK);
            let answer = client.read_to_end(LARGEST as usize).await.unwrap();
            assert!(answer == body, "the answer has other bytes");
            if self.plant == "memory" {
                // Without the black box the compiler leaves the allocation out.
                std::mem::forget(std::hint::black_box(vec![1u8; 1024]));
            }
        }
    }

    async fn websocket(&mut self) {
        let stream = connect(self.websocket).await.unwrap().into_split();
        let stream = self.connector.connect(tls::name("localhost"), stream);
        let request = ClientRequest::new("localhost", "/echo");
        let socket = ritsu_ws::connect(stream.await.unwrap(), &request, Config::default());
        let mut socket = socket.await.unwrap();
        for _ in 0..1 + self.below(8) {
            let message = Message::Binary(self.body());
            socket.send(&message).await.unwrap();
            assert!(socket.recv().await.unwrap() == Some(message));
        }
        let status = CloseFrame::new(CloseCode::NORMAL, "done").unwrap();
        socket.close(status).await.unwrap();
    }

    /// Break off in one of the ways that a server has to survive.
    async fn rude(&mut self) {
        match self.below(4) {
            0 => drop(connect(self.https).await.unwrap()),
            1 => {
                let mut stream = connect(self.websocket).await.unwrap();
                let _ = stream.write_all(b"GET / HTTP/1.1\r\n\r\n").await;
            }
            2 => {
                let stream = connect(self.https).await.unwrap().into_split();
                let stream = self.connector.connect(tls::name("localhost"), stream);
                let mut stream = stream.await.unwrap();
                let head = b"POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 50000\r\n\r\nshort";
                stream.write_all(head).await.unwrap();
                stream.flush().await.unwrap();
            }
            _ => {
                let limit = sleep(Duration::from_micros(self.below(4000)));
                either(self.https(2), limit).await;
            }
        }
    }

    async fn timers(&mut self, count: bool) {
        for _ in 0..4 {
            let time = Duration::from_micros(self.below(20_000));
            let started = Instant::now();
            sleep(time).await;
            let late = started.elapsed().checked_sub(time);
            let late = late.expect("a timer was early").as_micros() as u64;
            if count {
                self.watch.late.fetch_max(late, Relaxed);
            }
            // One that is far away and goes before it fires.
            let short = sleep(Duration::from_micros(100));
            let first = either(sleep(Duration::from_secs(3600)), short).await;
            assert!(matches!(first, Either::Right(_)));
        }
    }

    async fn jobs(&mut self) {
        for id in 0..3 {
            let time = Duration::from_micros(self.below(3000));
            let job = blocking::spawn(move || {
                thread::sleep(time);
                id
            });
            if self.below(4) == 0 {
                // The job goes on and nobody asks for its result.
                either(job, sleep(time / 2)).await;
            } else {
                assert_eq!(job.await.ok(), Some(id));
            }
        }
    }

    async fn children(&mut self) {
        let children: Vec<Task<u64>> = (0..8)
            .map(|id| {
                let time = Duration::from_micros(self.below(2000));
                self.spawn.spawn(async move {
                    if id % 4 == 0 {
                        pending::<()>().await;
                    }
                    sleep(time).await;
                    id
                })
            })
            .collect();
        for (id, child) in children.into_iter().enumerate() {
            if id % 4 == 0 {
                child.abort();
                assert!(is_cancelled(&child.await.unwrap_err()));
            } else {
                assert_eq!(child.await.unwrap(), id as u64);
            }
        }
        let time = Duration::from_micros(self.below(1000));
        self.spawn.spawn(sleep(time)).detach();
        // A local task cannot move, and its handle neither, so it says itself that it ended.
        let ended = CancellationToken::new();
        let end = ended.clone();
        spawn_local(async move {
            sleep(time).await;
            end.cancel();
        });
        ended.cancelled().await;
    }

    async fn round(mut self, id: u64, blocked: bool) {
        let watch = self.watch.clone();
        // An own order for each client, so that the kinds of work overlap.
        for step in 0..6 {
            match (id + step) % 6 {
                0 => {
                    let _work = watch.begin("https");
                    let requests = 1 + self.below(6);
                    self.https(requests).await;
                }
                1 => {
                    let _work = watch.begin("websocket");
                    self.websocket().await;
                }
                2 => {
                    let _work = watch.begin("rude");
                    self.rude().await;
                }
                3 => {
                    let _work = watch.begin("timers");
                    self.timers(!blocked).await;
                }
                4 => {
                    let _work = watch.begin("jobs");
                    self.jobs().await;
                }
                _ => {
                    let _work = watch.begin("scopes");
                    let number = self.below(1000);
                    scopes(&self.spawn, number).await;
                }
            }
            let _work = watch.begin("children");
            self.children().await;
            if self.below(50) == 0 {
                let _work = watch.begin("long_turn");
                thread::sleep(Duration::from_millis(1 + self.below(30)));
            }
        }
    }
}

/// A planted fault: the wake of the inner future goes nowhere.
struct LostWake<F>(Pin<Box<F>>, bool);
impl<F: Future> Future for LostWake<F> {
    type Output = F::Output;
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<F::Output> {
        if std::mem::replace(&mut self.1, true) {
            return Poll::Pending;
        }
        self.0
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
    }
}

async fn echo<S: AsyncRead + AsyncWrite>(
    mut exchange: Exchange<S>,
) -> Result<(), ritsu_http::Error> {
    let body = exchange.read_to_end(LARGEST as usize).await?;
    exchange.respond(Response::new(Status::OK).body(body)).await
}

/// Accept for the whole run. Clients that break off are errors of their connection only.
fn serve(spawn: &Spawn, acceptor: &Arc<Acceptor>, websocket: bool) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let address = listener.local_addr().unwrap();
    let (acceptor, inner) = (acceptor.clone(), spawn.clone());
    let server = async move {
        loop {
            let stream = match accept(&listener).await {
                Ok(stream) => stream.into_split(),
                // A client may be gone before anybody accepts it.
                Err(error) => {
                    println!("accept: {error}");
                    continue;
                }
            };
            let acceptor = acceptor.clone();
            let connection = async move {
                let Ok(stream) = acceptor.accept(stream).await else {
                    return;
                };
                if !websocket {
                    let connection = ServerConnection::new(stream, ServerConfig::default());
                    let _ = connection.run(&echo).await;
                    return;
                }
                let options = ServerOptions::default();
                let socket = ritsu_ws::accept(stream, &options, Config::default());
                let Ok(mut socket) = socket.await else {
                    return;
                };
                while let Ok(Some(message)) = socket.recv().await {
                    if socket.send(&message).await.is_err() {
                        return;
                    }
                }
            };
            inner.spawn(connection).detach();
        }
    };
    spawn.spawn(server).detach();
    address
}

/// Tasks, places, sources, timers and descriptors have to be back at `start`.
async fn settle(spawn: &Spawn, start: Option<(Held, usize)>) -> (Held, usize) {
    let end = Instant::now() + SETTLE;
    let mut last = (spawn.held(), descriptors());
    let mut same = 0;
    loop {
        // The first time nobody knows the start, so wait until nothing changes for a second.
        if start.map_or(same == 100, |start| start == last) {
            return last;
        }
        if Instant::now() > end {
            println!("LEFT after a round: {last:?} and not {start:?} (what is held, descriptors)");
            println!("{}", spawn.report());
            exit(1);
        }
        sleep(Duration::from_millis(10)).await;
        let now = (spawn.held(), descriptors());
        same = if now == last { same + 1 } else { 0 };
        last = now;
    }
}

pub fn run(options: &Options) {
    let core = Core::new(options.workers, &options.spread);
    let (spawn, watch) = (core.spawner(), Arc::new(Watch::default()));
    let inner = spawn.clone();
    watch.guard(move || inner.report());
    let authority = tls::Authority::new();
    let acceptor = Arc::new(Acceptor::new(Arc::new(authority.server("localhost"))));
    let connector = Arc::new(Connector::new(Arc::new(authority.client())));
    let https = serve(&spawn, &acceptor, false);
    let websocket = serve(&spawn, &acceptor, true);

    let started = Instant::now();
    let warm = (options.time / 6).max(Duration::from_secs(10));
    let mut random = SplitMix64::new(options.seed);
    let (mut start, mut base, mut told) = (None, 0, Duration::ZERO);
    while started.elapsed() < options.time {
        let round = watch.rounds.load(Relaxed);
        let blocked = random.next_u64().is_multiple_of(3);
        let clients: Vec<_> = (0..options.clients as u64)
            .map(|id| {
                let client = Client {
                    spawn: spawn.clone(),
                    watch: watch.clone(),
                    connector: connector.clone(),
                    https,
                    websocket,
                    random: SplitMix64::new(random.next_u64()),
                    plant: options.plant.clone(),
                };
                spawn.spawn(client.round(id, blocked))
            })
            .collect();
        core.block_on(async {
            if blocked {
                let _work = watch.begin("blocked");
                sleep(Duration::from_millis(random.next_u64() % 100)).await;
                let time = Duration::from_millis(20 + random.next_u64() % 80);
                let turns = (0..2 * options.workers)
                    .map(|_| spawn.spawn(async move { thread::sleep(time) }));
                for turn in turns.collect::<Vec<_>>() {
                    turn.await.unwrap();
                }
            }
            for client in clients {
                client.await.unwrap();
            }
            match options.plant.as_str() {
                "task" if round == 3 => spawn.spawn(pending::<()>()).detach(),
                "wake" if round == 3 => {
                    let _work = watch.begin("timers");
                    let lost = LostWake(Box::pin(sleep(Duration::from_millis(1))), false);
                    spawn.spawn(lost).await.unwrap();
                }
                _ => {}
            }
            let _work = watch.begin("settle");
            start = Some(settle(&spawn, start).await);
        });
        watch.rounds.fetch_add(1, Relaxed);

        let time = started.elapsed();
        if time < told + Duration::from_secs(10) && time < options.time {
            continue;
        }
        told = time;
        let memory = resident_kib().unwrap_or(0);
        println!(
            "{}s seed={} rounds={} rss={memory}KiB latest_timer={}us{}",
            time.as_secs(),
            options.seed,
            round + 1,
            watch.late.load(Relaxed),
            watch.done()
        );
        if base == 0 || time <= warm {
            base = base.max(memory);
        } else if memory > base + GROWTH_KIB {
            println!("MEMORY grew from {base} KiB in the warm-up to {memory} KiB");
            println!("{}", spawn.report());
            exit(1);
        }
    }
    if let Err(stuck) = core.shutdown(SETTLE) {
        println!("SHUTDOWN: {stuck}");
        exit(1);
    }
    println!(
        "ended without a finding, start of each round {:?}",
        start.unwrap()
    );
}
