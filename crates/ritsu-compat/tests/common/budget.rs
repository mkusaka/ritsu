//! An HTTP/1.1 client and its server over `FromTokio` in one Tokio task, which spends
//! its budget at moments that the input chooses.
//!
//! The first byte is the size of the pipe. Each request takes five bytes: what the
//! server did before it, the budget to spend first, the lengths of both bodies, and
//! the size of a write. Another task, polled first, can spend budget in later turns.
use ritsu::{
    future::race,
    io::{AsyncRead, AsyncWrite, Transfer},
};
use ritsu_compat::FromTokio;
use ritsu_http::{
    proto::{Headers, Method},
    ClientConnection, ConnectionConfig,
};
use std::{collections::BTreeSet, future::pending, io::IoSlice};
use tokio::{
    io::DuplexStream,
    task::coop::{consume_budget, has_budget_remaining},
};

const MOST: usize = 1 << 12;

/// Spend this much of the turn. The task goes on in the same turn.
async fn spend(units: u8) {
    for _ in 0..units {
        if !has_budget_remaining() {
            break;
        }
        consume_budget().await;
    }
}

/// Bytes that differ between rounds and between the two directions.
fn body(round: usize, length: usize, salt: usize) -> Vec<u8> {
    (0..length)
        .map(|at| (at * 7 + round * 31 + salt) as u8)
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum End {
    Length,
    /// The end of the stream ends the body.
    Close,
    /// The stream ends before the body does.
    Cut,
}

fn answer(round: usize, length: usize, end: End) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 200 OK\r\nRound: {round}\r\n").into_bytes();
    if end != End::Close {
        let promised = length + usize::from(end == End::Cut);
        out.extend_from_slice(format!("Content-Length: {promised}\r\n").as_bytes());
    }
    out.extend_from_slice(b"\r\n");
    out.extend(body(round, length, 1));
    out
}

/// Read one request, compare it and answer it.
async fn serve(
    far: &mut FromTokio<DuplexStream>,
    round: usize,
    sent: &[u8],
    reply: &[u8],
    step: usize,
    end: End,
) {
    let mut got = Vec::new();
    let head = loop {
        let mut part = [0; 61];
        let n = far.read(&mut part).await.unwrap();
        assert!(n > 0, "the request ended early");
        got.extend_from_slice(&part[..n]);
        let head = got.windows(4).position(|four| four == b"\r\n\r\n");
        if let Some(head) = head.filter(|head| got.len() >= head + 4 + sent.len()) {
            break head;
        }
    };
    assert!(got.starts_with(format!("POST /{round} ").as_bytes()));
    assert_eq!(&got[head + 4..], sent, "request body");
    for part in reply.chunks(step) {
        if step % 2 == 0 {
            Transfer::new(part).write_all(far).await.unwrap();
            continue;
        }
        let (one, two) = part.split_at(part.len() / 2);
        let n = far
            .write_vectored(&[IoSlice::new(one), IoSlice::new(two)])
            .await
            .unwrap();
        Transfer::new(&part[n..]).write_all(far).await.unwrap();
    }
    far.flush().await.unwrap();
    if end != End::Length {
        far.close_write().await.unwrap();
    }
}

async fn rounds(data: &[u8]) -> BTreeSet<&'static str> {
    let mut seen = BTreeSet::new();
    let mut data = data.iter().copied();
    let size = 1 + 8 * usize::from(data.next().unwrap_or(0));
    let (near, far) = tokio::io::duplex(size);
    let mut far = FromTokio::new(far);
    let mut client = ClientConnection::new(FromTokio::new(near), ConnectionConfig::default());
    let mut host = Headers::new();
    host.append("Host", "a").unwrap();
    let mut round = 0;
    while let Some(plan) = data.next().filter(|_| client.is_reusable()) {
        let mut next = || data.next().unwrap_or(0);
        let (units, up, down, step) = (next(), next(), next(), 1 + usize::from(next()));
        let noise: Vec<u8> = (0..plan >> 5).map(|_| next()).collect();
        round += 1;
        // Only a used connection is looked at. Nothing of the round before is left in the
        // pipe, so this write has room.
        let stale = match plan & 7 {
            _ if round == 1 => false,
            0 => {
                let old = answer(round - 1, usize::from(down), End::Length);
                far.write(&old).await.unwrap() > 0
            }
            1 => {
                far.close_write().await.unwrap();
                true
            }
            _ => false,
        };
        let end = match plan >> 3 & 3 {
            0 => End::Close,
            1 => End::Cut,
            _ => End::Length,
        };
        let sent = body(round, usize::from(up), 0);
        let received = body(round, usize::from(down), 1);
        let reply = answer(round, received.len(), end);
        spend(units).await;
        let spent = !has_budget_remaining();

        let target = format!("/{round}");
        let ask = async {
            let head = match client.send(&Method::Post, &target, &host, &*sent).await {
                Ok(head) => head,
                Err(_) => return false,
            };
            assert!(!stale, "a request on a connection with old input");
            let expected = round.to_string();
            assert_eq!(head.headers.get_only("round"), Some(&*expected));
            let got = client.read_to_end(MOST).await;
            if end == End::Cut {
                assert!(got.is_err(), "a cut body looks complete");
            } else {
                assert_eq!(got.unwrap(), received, "response body");
            }
            true
        };
        let neighbour = async {
            for &units in &noise {
                spend(units).await;
                tokio::task::yield_now().await;
            }
            pending().await
        };
        let serve = async {
            // A server that has closed its side answers nothing.
            if !stale {
                serve(&mut far, round, &sent, &reply, step, end).await;
            }
            pending().await
        };
        let answered = race(neighbour, race(ask, serve)).await;
        // A neighbour may take the budget of both looks. Then the client cannot know.
        assert!(
            answered || stale || !noise.is_empty(),
            "an idle connection was refused"
        );
        seen.insert(match (stale, answered, spent) {
            (true, _, true) => "stale without budget",
            (true, _, false) => "stale",
            (_, false, _) => "refused",
            (_, true, true) => "answered without budget",
            (_, true, false) => "answered",
        });
        if answered {
            seen.insert(match end {
                End::Length => "length",
                End::Close => "close",
                End::Cut => "cut",
            });
            assert_eq!(client.is_reusable(), end == End::Length);
        } else {
            break;
        }
    }
    drop(client);
    // A refused request was not written, and the end follows the last one.
    assert_eq!(
        far.read(&mut [0; 9]).await.unwrap(),
        0,
        "bytes after the end"
    );
    seen
}

/// Run one input and return what it reached.
pub fn exercise(data: &[u8]) -> BTreeSet<&'static str> {
    let runtime = tokio::runtime::Builder::new_current_thread();
    let runtime = { runtime }.build().unwrap();
    runtime.block_on(rounds(data))
}
