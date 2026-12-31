//! Replay TLC paths of scripts/models/Recovery.tla on a server connection in virtual
//! time. One tick is a second. Setup, seats and accepts belong to `serve`, not to this.
use ritsu::{
    io::{AsyncRead, AsyncWrite},
    time::{now, sleep, TestClock},
    LocalExecutor,
};
use ritsu_http::{
    proto::{Headers, Status},
    BodyRate, Error, Exchange, Response, ServerConfig, ServerConnection,
};
use std::{
    collections::VecDeque,
    future::{pending, poll_fn},
    io,
    sync::{Arc, Mutex},
    task::Poll,
    time::{Duration, Instant},
};

/// Bytes that buy one tick of a slow reader. A response has two such parts.
const PART: usize = 200;
const TICK: Duration = Duration::from_secs(1);

#[derive(Clone, Debug)]
struct Event {
    op: &'static str,
    /// The phase after it.
    phase: &'static str,
    at: u32,
    last: bool,
}

struct Script {
    start: Instant,
    events: VecDeque<Event>,
    /// Written since the last request head.
    sent: usize,
    /// Take the head of a streamed response at once.
    free: bool,
    /// Responses in memory.
    charge: usize,
    released: Option<Duration>,
}

#[derive(Clone)]
struct Shared(Arc<Mutex<Script>>);
impl Shared {
    fn front(&self) -> Option<Event> {
        self.0.lock().unwrap().events.front().cloned()
    }
    fn pop(&self) {
        self.0.lock().unwrap().events.pop_front();
    }
    fn clock(&self) -> Duration {
        now() - self.0.lock().unwrap().start
    }
    /// The next event of this kind of operation, at its time. Another event means that
    /// the peer is silent. A new operation shows that the limit before it has passed.
    async fn next(&self, mine: &[&str]) -> Event {
        while let Some(event) = self.front().filter(|event| event.op == "Expire") {
            let due = TICK * event.at;
            assert!(self.clock() <= due, "the limit passed too late");
            if self.clock() < due {
                break;
            }
            self.pop();
        }
        loop {
            let Some(event) = self.front() else {
                return pending().await;
            };
            let interrupt = event.op == "Interrupt";
            if !interrupt && !mine.contains(&event.op) {
                return pending().await;
            }
            let due = TICK * event.at;
            let left = due
                .checked_sub(self.clock())
                .expect("too late for the peer");
            if !left.is_zero() {
                sleep(left).await;
            }
            self.pop();
            if !interrupt {
                return event;
            }
            let mut woken = false;
            poll_fn(|cx| {
                if std::mem::replace(&mut woken, true) {
                    return Poll::Ready(());
                }
                cx.waker().wake_by_ref();
                Poll::Pending
            })
            .await;
        }
    }
}

struct Link(Shared);
impl Drop for Link {
    fn drop(&mut self) {
        let time = self.0.clock();
        assert!(self.0 .0.lock().unwrap().released.replace(time).is_none());
    }
}

const READS: [&str; 9] = [
    "First",
    "Blank",
    "Parsed",
    "Upload",
    "Malformed",
    "Piece",
    "Drained",
    "Trickle",
    "HalfClose",
];

impl AsyncRead for Link {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        let mut mine = READS.to_vec();
        mine.push("Disconnect");
        let event = self.0.next(&mine).await;
        let length = |n| format!("OST /{n} HTTP/1.1\r\nHost: a\r\nContent-Length: {n}\r\n\r\n");
        let bytes = match event.op {
            // The next event decides what this byte begins.
            "First" => match self.0.front().unwrap().op {
                "Blank" | "Malformed" => "\r".to_owned(),
                _ => "P".into(),
            },
            "Blank" | "Malformed" => "\n".into(),
            // The handler leaves the last byte of a body for the drain.
            "Parsed" | "Upload" => {
                self.0 .0.lock().unwrap().sent = 0;
                length(if event.op == "Parsed" { 1 } else { 3 })
            }
            "Piece" | "Drained" => "x".into(),
            "Trickle" => "O".into(),
            "HalfClose" => String::new(),
            _ => return Err(io::ErrorKind::ConnectionReset.into()),
        };
        dst[..bytes.len()].copy_from_slice(bytes.as_bytes());
        Ok(bytes.len())
    }
}
impl AsyncWrite for Link {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        let mut more = false;
        if !self.0 .0.lock().unwrap().free {
            let event = self.0.next(&["Take", "Disconnect"]).await;
            if event.op != "Take" {
                return Err(io::ErrorKind::ConnectionReset.into());
            }
            more = event.phase == "Write";
        }
        let mut script = self.0 .0.lock().unwrap();
        // The first part ends where the bytes have bought one tick. A refusal is shorter.
        let count = if more {
            (PART - script.sent).min(src.len() - 1)
        } else {
            src.len()
        };
        script.sent += count;
        Ok(count)
    }
    async fn flush(&mut self) -> io::Result<()> {
        if !self.0 .0.lock().unwrap().free
            && self.0.next(&["Flushed", "Disconnect"]).await.op != "Flushed"
        {
            return Err(io::ErrorKind::ConnectionReset.into());
        }
        Ok(())
    }
    async fn close_write(&mut self) -> io::Result<()> {
        match self.0.next(&["Closed", "Disconnect"]).await.op {
            "Closed" => Ok(()),
            _ => Err(io::ErrorKind::ConnectionReset.into()),
        }
    }
}

/// A response whose head and body are two parts.
fn body(last: bool) -> Vec<u8> {
    let close = if last { "Connection: close\r\n" } else { "" };
    let date = "Date: Thu, 31 Dec 2026 00:00:00 GMT\r\n";
    let head = format!("HTTP/1.1 200 OK\r\n{date}{close}Content-Length: 300\r\n\r\n");
    vec![b'x'; 2 * PART - head.len()]
}

struct Charge(Shared);
impl Drop for Charge {
    fn drop(&mut self) {
        self.0 .0.lock().unwrap().charge -= 1;
    }
}

async fn handle(script: Shared, mut exchange: Exchange<Link>) -> Result<(), Error> {
    let mut begun = false;
    let mut failed = None;
    let last = loop {
        match script.front().map(|event| event.op) {
            Some("Answer") => {
                let event = script.next(&["Answer"]).await;
                script.0.lock().unwrap().free = true;
                let length = Some(body(event.last).len() as u64);
                exchange.start(Status::OK, Headers::new(), length).await?;
                script.0.lock().unwrap().free = false;
                begun = true;
            }
            Some("Respond") => break script.next(&["Respond"]).await.last,
            _ => match exchange.read(&mut [0]).await {
                Ok(count) => assert_eq!(count, 1),
                Err(error @ Error::Timeout(_)) => {
                    failed = Some(error);
                    break script.next(&["Respond"]).await.last;
                }
                Err(error) => return Err(error),
            },
        }
    };
    if let Some(error) = failed {
        return Err(error);
    }
    script.0.lock().unwrap().charge += 1;
    let _charge = Charge(script.clone());
    if begun {
        exchange.write(&body(last)).await
    } else {
        exchange
            .respond(Response::new(Status::OK).body(body(last)))
            .await
    }
}

fn config() -> ServerConfig {
    let rate = |bytes| {
        let mut rate = BodyRate::default();
        (rate.bytes_per_second, rate.grace) = (bytes, 2 * TICK);
        Some(rate)
    };
    let mut config = ServerConfig::default();
    config.idle_timeout = 2 * TICK;
    config.header_timeout = TICK;
    config.body_timeout = 2 * TICK;
    config.body_total_timeout = 3 * TICK;
    config.min_body_rate = rate(1);
    config.write_timeout = 2 * TICK;
    config.min_response_rate = rate(PART as u64);
    config.drain_timeout = TICK;
    config.max_connection_age = 3 * TICK;
    config
}

/// The bound of docs/overload.md without the setup. The rates allow three
/// ticks for the body, capped by its total, and four for the response.
fn bound(config: &ServerConfig) -> Duration {
    let exchange = config.body_total_timeout + TICK + 4 * TICK;
    config.max_connection_age - TICK
        + 2 * (config.idle_timeout + config.header_timeout)
        + 2 * exchange
        + config.write_timeout
        + 2 * config.drain_timeout
}

#[test]
fn system_model_recovery() {
    let text: &'static str = include_str!("../../../scripts/models/Recovery.trace");
    let mut longest = Duration::ZERO;
    for path in text.trim().split("\n\n") {
        let mut lines = path
            .lines()
            .map(|line| {
                let fields: Vec<_> = line.split_whitespace().collect();
                let [op, phase, _seats, _charge, hold, last] = fields[..] else {
                    panic!("{line}")
                };
                (op, phase, hold.parse::<u32>().unwrap(), last == "TRUE")
            })
            .skip_while(|step| step.0 != "Ready");
        // One path ends in the setup.
        let Some((_, _, setup, _)) = lines.next() else {
            assert!(path.ends_with("Expire Gone 1 0 1 FALSE"));
            continue;
        };
        let steps: Vec<_> = lines.collect();
        let &(end, "Gone", hold, _) = steps.last().unwrap() else {
            panic!("{path}")
        };
        let events = steps
            .iter()
            .filter(|step| step.0 != "Tick")
            .map(|&(op, phase, hold, last)| Event {
                op,
                phase,
                at: hold - setup,
                last,
            })
            .collect();
        TestClock::new().run_until(&LocalExecutor::new(), async {
            let shared = Shared(Arc::new(Mutex::new(Script {
                start: now(),
                events,
                sent: 0,
                free: false,
                charge: 0,
                released: None,
            })));
            let handler = |exchange| handle(shared.clone(), exchange);
            let _ = ServerConnection::new(Link(shared.clone()), config())
                .run(&handler)
                .await;
            let script = shared.0.lock().unwrap();
            let held = script.released.expect("the stream is still open");
            assert_eq!(held, TICK * (hold - setup), "{path}");
            // Only a limit can end the connection without an event of the peer.
            let rest: Vec<_> = script.events.iter().map(|event| event.op).collect();
            assert_eq!(
                rest,
                if end == "Expire" {
                    vec!["Expire"]
                } else {
                    vec![]
                },
                "{path}"
            );
            assert_eq!(script.charge, 0);
            longest = longest.max(held);
        });
    }
    // The first path is the worst case of the model, and the bound is exact.
    assert_eq!(longest, bound(&config()));
}
