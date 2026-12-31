//! Cleartext replay for server-only counts and the paired screen.
use super::{open, signal, Payload, Result, Sender, CHUNK};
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

fn fixture(shape: &str) -> Result<(Request<Payload>, usize)> {
    let (fields, upload, reply) = match shape {
        "get1" | "burst100" => (1, 0, 0),
        "get30" => (30, 0, 0),
        "reply1k" => (1, 0, 1024),
        "post16k" => (1, 16384, 0),
        _ => return Err("bad cost fixture".into()),
    };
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

fn wait_until(time: u64) {
    // A millisecond Tokio timer is too coarse for the launch-lag gate.
    let delay = time.saturating_sub(nanos(ClockId::Monotonic));
    if delay != 0 {
        std::thread::sleep(Duration::from_nanos(delay));
    }
}

async fn batch(tx: &mut Sender, shape: &str, depth: usize, due: Option<u64>) -> Result<Vec<u64>> {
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
            Ok::<_, receive::Error>(due.map(|t| nanos(ClockId::Monotonic) - t))
        });
    }
    let mut latencies = Vec::new();
    while let Some(done) = replies.join_next().await {
        latencies.extend(done??);
    }
    Ok(latencies)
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

pub(super) async fn peer(port: u16, case: &str, mode: &str) -> Result<()> {
    let (shape, load) = case.split_once('-').ok_or("bad cost case")?;
    let depth = if shape == "burst100" {
        100
    } else {
        match load {
            "serial" | "paced" => 1,
            "train" => 32,
            "window" => 16,
            _ => return Err("bad cost load".into()),
        }
    };
    let mut drivers = JoinSet::new();
    let mut tx = open(port, None, &mut drivers).await?;
    batch(&mut tx, shape, 1, None).await?;
    match mode {
        "smoke" => {
            for _ in 0..2 {
                batch(&mut tx, shape, depth, None).await?;
            }
            signal("ready");
        }
        "count" => {
            signal("ready");
            let rounds: usize = read_command()?.trim().parse()?;
            for _ in 0..rounds {
                batch(&mut tx, shape, depth, None).await?;
            }
            signal(format_args!("done,{}", rounds * depth));
            // Keep the connection open through the counter snapshot.
            read_command()?;
        }
        "screen" => {
            for _ in 0..2 {
                batch(&mut tx, shape, depth, None).await?;
            }
            signal("ready");
            let control = read_command()?;
            let mut args = control.split_ascii_whitespace();
            let mut arg = || -> Result<u64> { Ok(args.next().ok_or("short window")?.parse()?) };
            let start = arg()?;
            let end = start + arg()?;
            let interval = arg()? * depth as u64;
            wait_until(start);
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
                wait_until(due);
                launches.push(nanos(ClockId::Monotonic) - due);
                latencies.extend(batch(&mut tx, shape, depth, Some(due)).await?);
            }
            wait_until(end);
            if latencies.is_empty() || drivers.try_join_next().is_some() {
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
        }
        _ => return Err("bad cost mode".into()),
    }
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
