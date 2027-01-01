//! Cleartext replay for server-only counts and the paired screen.
use super::{open, signal, wire::Wire, Payload, Result, Sender, CHUNK};
use http_body_util::BodyExt;
use hyper::{body::Incoming, Request};
use rustix::time::{clock_gettime, ClockId};
use std::{io, time::Duration};
use tokio::task::JoinSet;

pub(super) async fn check(mut body: Incoming, mut left: usize) -> Result<()> {
    while let Some(frame) = body.frame().await {
        let frame = frame?;
        let bytes = frame.data_ref().ok_or("unexpected trailers")?;
        left = left.checked_sub(bytes.len()).ok_or("long body")?;
        if bytes.as_ref() != &CHUNK[..bytes.len()] {
            return Err("wrong body bytes".into());
        }
    }
    if left != 0 {
        return Err("short body".into());
    }
    Ok(())
}

/// Fields, bytes sent and bytes received.
fn cost(shape: &str) -> Result<(usize, usize, usize)> {
    Ok(match shape {
        "get1" | "burst100" => (1, 0, 0),
        "get30" => (30, 0, 0),
        "reply1k" => (1, 0, 1024),
        "post16k" => (1, 16384, 0),
        _ => return Err("bad cost fixture".into()),
    })
}

fn fixture(shape: &str) -> Result<(Request<Payload>, usize)> {
    let (fields, upload, reply) = cost(shape)?;
    let mut head = Request::builder()
        .method(if upload == 0 { "GET" } else { "POST" })
        .uri(format!("http://localhost/cost/{shape}"));
    for i in 0..fields {
        head = head.header(format!("x-{i:02}"), "abcdefghijklmnop");
    }
    Ok((head.body(Payload(upload))?, reply))
}

fn nanos(clock: ClockId) -> u64 {
    let time = clock_gettime(clock);
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

/// Sleep, but not in the last `spin` nanoseconds. A long sleep can end milliseconds late.
fn wait_until(time: u64, spin: u64) {
    let delay = time.saturating_sub(spin + nanos(ClockId::Monotonic));
    if delay != 0 {
        std::thread::sleep(Duration::from_nanos(delay));
    }
    while nanos(ClockId::Monotonic) < time {
        std::hint::spin_loop();
    }
}

async fn batch(tx: &mut Sender, shape: &str, depth: usize) -> Result<()> {
    tx.ready().await?;
    let mut replies = JoinSet::new();
    for _ in 0..depth {
        let (head, size) = fixture(shape)?;
        let reply = tx.send_request(head);
        replies.spawn(async move {
            let res = reply.await?;
            if res.status() != 200 {
                return Err("not 200".into());
            }
            check(res.into_body(), size).await?;
            Ok::<_, receive::Error>(())
        });
    }
    while let Some(done) = replies.join_next().await {
        done??;
    }
    Ok(())
}

fn read_command() -> Result<String> {
    let mut line = String::new();
    if io::stdin().read_line(&mut line)? == 0 {
        return Err("controller closed".into());
    }
    Ok(line)
}

fn p99(samples: &mut [u64]) -> u64 {
    samples.sort_unstable();
    samples[(samples.len() * 99).div_ceil(100) - 1]
}

fn depth(shape: &str, load: &str) -> Result<usize> {
    Ok(match (shape, load) {
        ("burst100", _) => 100,
        (_, "serial" | "paced") => 1,
        (_, "train") => 32,
        (_, "window") => 16,
        _ => return Err("bad cost load".into()),
    })
}

/// Drive an instruction count with Hyper, whose peer runs outside the counter.
pub(super) async fn count(port: u16, case: &str) -> Result<()> {
    let (shape, load) = case.split_once('-').ok_or("bad cost case")?;
    let depth = depth(shape, load)?;
    let mut drivers = JoinSet::new();
    let mut tx = open(port, None, &mut drivers).await?;
    batch(&mut tx, shape, 1).await?;
    signal("ready");
    let rounds: usize = read_command()?.trim().parse()?;
    for _ in 0..rounds {
        batch(&mut tx, shape, depth).await?;
    }
    signal(format_args!("done,{}", rounds * depth));
    // Keep the connection open through the counter snapshot.
    read_command()?;
    Ok(())
}

/// Take one timed window, or only verify the fixture.
pub(super) fn screen(port: u16, case: &str, smoke: bool) -> Result<()> {
    let (shape, load) = case.split_once('-').ok_or("bad cost case")?;
    let depth = depth(shape, load)?;
    let (fields, upload, reply) = cost(shape)?;
    let mut wire = Wire::open(port, shape, fields, upload, reply)?;
    for depth in [1, depth, depth] {
        wire.batch(depth, || ())?;
    }
    signal("ready");
    if smoke {
        return Ok(());
    }
    let control = read_command()?;
    let mut args = control.split_ascii_whitespace();
    let mut arg = || -> Result<u64> { Ok(args.next().ok_or("short window")?.parse()?) };
    let start = arg()?;
    let end = start + arg()?;
    let interval = arg()? * depth as u64;
    wait_until(start, 0);
    let cpu = nanos(ClockId::ProcessCPUTime);
    let mut latencies = Vec::new();
    let mut launches = Vec::new();
    for turn in 0.. {
        let now = nanos(ClockId::Monotonic);
        let due = if load == "paced" {
            start + turn * interval
        } else {
            now
        };
        if due >= end || now >= end {
            break;
        }
        wait_until(due, interval / 20);
        // A late reply delays the next launch too. That is latency, not lag of the peer.
        launches.push(nanos(ClockId::Monotonic) - due.max(now));
        wire.batch(depth, || latencies.push(nanos(ClockId::Monotonic) - due))?;
    }
    wait_until(end, 0);
    if latencies.is_empty() || !wire.is_quiet()? {
        return Err("incomplete measure window".into());
    }
    signal(format_args!(
        "{} {} {} {} {}",
        latencies.len(),
        nanos(ClockId::Monotonic),
        nanos(ClockId::ProcessCPUTime) - cpu,
        p99(&mut latencies),
        p99(&mut launches).max(1)
    ));
    Ok(())
}

#[test]
fn shapes() {
    for (shape, fields, bytes, reply) in [
        ("get1", 1, 0, 0),
        ("get30", 30, 0, 0),
        ("reply1k", 1, 0, 1024),
        ("post16k", 1, 16384, 0),
        ("burst100", 1, 0, 0),
    ] {
        let (head, len) = fixture(shape).unwrap();
        assert_eq!(
            (head.headers().len(), head.body().0, len),
            (fields, bytes, reply)
        );
    }
}
