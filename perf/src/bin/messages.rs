//! Same-thread, directly polled communication paths. The comparison
//! mailbox and handoff are protocols assembled from Tokio primitives.
use ritsu::{
    channel::{actor, pipe, priority, rendezvous},
    io::{AsyncRead, AsyncWrite},
};
use smol::io::{AsyncReadExt, AsyncWriteExt};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    cmp::Reverse,
    collections::BinaryHeap,
    future::Future,
    hint::black_box,
    task::{Context, Poll, Waker},
    time::Instant,
};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const COUNT: usize = 16_384;
macro_rules! sample {
    ($round:expr,$case:literal,$engine:literal,$index:ident,$body:block) => {{
        let region=Region::new(GLOBAL);
        let start=Instant::now();
        for $index in 0..COUNT $body
        let elapsed=start.elapsed().as_nanos();
        let stats=region.change();
        println!("{},{},{},{},{},{},{}",$case,$engine,$round,COUNT,elapsed,stats.allocations,stats.bytes_allocated);
    }};
}
macro_rules! ready {
    ($future:expr,$cx:expr) => {{
        // Piper can self-wake and yield even with space available.
        let mut op = std::pin::pin!($future);
        let mut yields = 0;
        loop {
            if let Poll::Ready(value) = op.as_mut().poll($cx) {
                break value;
            }
            yields += 1;
            assert!(yields < 128, "unexpected blocked operation");
        }
    }};
}
macro_rules! one {
    ($round:expr,$engine:literal,$make:expr,$cx:expr) => {{
        sample!($round,"oneshot",$engine,i,{
            let (tx,rx)=$make;
            let mut wait=std::pin::pin!(rx);
            assert!(wait.as_mut().poll($cx).is_pending());
            tx.send(i).unwrap();
            assert!(matches!(wait.as_mut().poll($cx),Poll::Ready(Ok(value)) if value==i));
        });
    }};
}
macro_rules! bytes {
    ($round:expr,$engine:literal,$make:expr,$cx:expr) => {{
        let (mut reader, mut writer) = $make;
        let mut src = [0u8; 1024];
        let mut dst = [0u8; 1024];
        sample!($round, "pipe1024", $engine, i, {
            src[0] = i as u8;
            assert_eq!(ready!(writer.write(black_box(&src)), $cx).unwrap(), 1024);
            assert_eq!(ready!(reader.read(black_box(&mut dst)), $cx).unwrap(), 1024);
            assert_eq!(dst, src);
        });
    }};
}
fn native(round: usize, cx: &mut Context<'_>) {
    one!(round, "ritsu", ritsu::channel::oneshot::channel(), cx);
    bytes!(round, "ritsu", pipe::pipe(4096), cx);
    let (addr, mut inbox) = actor::bounded::<usize, usize>(1);
    sample!(round, "ask", "ritsu", i, {
        let mut wait = std::pin::pin!(addr.ask(i));
        assert!(wait.as_mut().poll(cx).is_pending());
        let item = inbox.try_recv().unwrap();
        item.reply.unwrap().send(item.message).unwrap();
        assert_eq!(wait.as_mut().poll(cx), Poll::Ready(Ok(i)));
    });
    let (tx, rx) = rendezvous::channel();
    sample!(round, "handoff", "ritsu", i, {
        let mut send = std::pin::pin!(tx.send(i));
        assert!(send.as_mut().poll(cx).is_pending());
        assert_eq!(rx.try_recv().unwrap(), i);
        assert_eq!(send.as_mut().poll(cx), Poll::Ready(Ok(())));
    });
    let (tx, rx) = priority::bounded(16);
    sample!(round, "priority16", "ritsu", i, {
        for j in 0..16 {
            tx.try_send((j % 4) as u8, i + j).unwrap();
        }
        for k in 0..16 {
            let p = 3 - k / 4;
            assert_eq!(rx.try_recv().unwrap(), (p as u8, i + p + (k % 4) * 4));
        }
    });
}
fn reference(round: usize, cx: &mut Context<'_>) {
    one!(round, "tokio", tokio::sync::oneshot::channel(), cx);
    bytes!(round, "piper", piper::pipe(4096), cx);
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    sample!(round, "ask", "tokio", i, {
        let mut wait = std::pin::pin!(async {
            let (answer, receipt) = tokio::sync::oneshot::channel::<usize>();
            tx.send((i, answer)).await.unwrap();
            receipt.await
        });
        assert!(wait.as_mut().poll(cx).is_pending());
        let (item, answer) = rx.try_recv().unwrap();
        answer.send(item).unwrap();
        assert_eq!(wait.as_mut().poll(cx), Poll::Ready(Ok(i)));
    });
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    sample!(round, "handoff", "tokio_ack", i, {
        let mut wait = std::pin::pin!(async {
            let (ack, receipt) = tokio::sync::oneshot::channel();
            tx.send((i, ack)).await.unwrap();
            receipt.await
        });
        assert!(wait.as_mut().poll(cx).is_pending());
        let (item, ack) = rx.try_recv().unwrap();
        assert_eq!(item, i);
        ack.send(()).unwrap();
        assert_eq!(wait.as_mut().poll(cx), Poll::Ready(Ok(())));
    });
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let mut pending = BinaryHeap::with_capacity(16);
    sample!(round, "priority16", "tokio_batch", i, {
        for j in 0..16 {
            tx.try_send(((j % 4) as u8, Reverse(i + j))).unwrap();
        }
        for _ in 0..16 {
            pending.push(rx.try_recv().unwrap());
        }
        for k in 0..16 {
            let p = 3 - k / 4;
            assert_eq!(
                pending.pop().unwrap(),
                (p as u8, Reverse(i + p + (k % 4) * 4))
            );
        }
    });
}
fn main() {
    println!("case,engine,round,iterations,elapsed_ns,allocations,bytes");
    let cx = &mut Context::from_waker(Waker::noop());
    for round in 0..=12 {
        if round % 2 == 0 {
            native(round, cx);
            reference(round, cx);
        } else {
            reference(round, cx);
            native(round, cx);
        }
    }
}
