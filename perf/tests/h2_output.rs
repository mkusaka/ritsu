//! Output-only replay: 100 admitted streams, positive windows, no TLS or parser.
//! Run alone: the allocation counter is process-wide.
use ritsu::sync::Notify;
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    future::Future,
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc, Mutex,
    },
    task::{Context, Wake, Waker},
    time::Duration,
};

#[global_allocator]
static ALLOC: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

#[derive(Default)]
struct Calls(AtomicUsize);
impl Wake for Calls {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Relaxed);
    }
}

#[derive(Default)]
struct Mail {
    payload: Mutex<[Option<Box<[u8]>>; 3]>,
    receipt: Notify,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Pack {
    Frame,
    Reply,
    Turn,
}

fn check(mut wire: &[u8]) {
    let mut seen = [0; 100];
    while !wire.is_empty() {
        let i = (wire[8] / 2) as usize;
        let (len, kind, flags, payload) = match seen[i] {
            0 => (1, 1, 4, &[0x88][..]),
            1 => (64, 0, 0, &[i as u8; 64][..]),
            2 => (0, 0, 1, &[][..]),
            _ => panic!("frame after end"),
        };
        assert_eq!(
            wire[..9],
            [0, 0, len, kind, flags, 0, 0, 0, 2 * i as u8 + 1]
        );
        let end = 9 + payload.len();
        assert_eq!(&wire[9..end], payload);
        wire = &wire[end..];
        seen[i] += 1;
    }
    assert_eq!(seen, [3; 100]);
}

fn replay(pack: Pack, ready: usize) -> Vec<u8> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut tx = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut rx, _) = listener.accept().unwrap();
    tx.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
    let mail = [(); 100].map(|_| Mail::default());
    let calls = Arc::new(Calls::default());
    let waker = Waker::from(calls.clone());
    let cx = &mut Context::from_waker(&waker);
    let mut batch = Vec::with_capacity(16384);
    let mut writes = 0;
    let mut batches = 0;
    let mut polls = 0;
    let mut turns = 0;
    let parts = if pack == Pack::Frame { 1 } else { 3 };
    let measured = Region::new(ALLOC);
    let mut children = mail
        .iter()
        .enumerate()
        .map(|(i, slot)| {
            Box::pin(async move {
                for first in (0..3).step_by(parts) {
                    for p in first..first + parts {
                        let bytes: Box<[u8]> = match p {
                            0 => Box::new([0x88]), // :status 200
                            1 => Box::new([i as u8; 64]),
                            _ => Box::new([]),
                        };
                        slot.payload.lock().unwrap()[p] = Some(bytes);
                    }
                    slot.receipt.notified().await;
                }
            })
        })
        .collect::<Vec<_>>();
    let indices = std::array::from_fn::<_, 100, _>(|i| i);
    // A wave starts with a scheduled owner. Never wait to fill a turn.
    for wave in indices.chunks(ready) {
        for &i in wave {
            assert!(children[i].as_mut().poll(cx).is_pending());
            polls += 1;
        }
        for first in (0..3).step_by(parts) {
            for group in wave.chunks(32 / parts) {
                turns += 1;
                for &i in group {
                    for p in first..first + parts {
                        let bytes = mail[i].payload.lock().unwrap()[p].take().unwrap();
                        let (kind, flags) = [(1, 4), (0, 0), (0, 1)][p];
                        batch.extend([0, 0, bytes.len() as u8, kind, flags]);
                        batch.extend((2 * i as u32 + 1).to_be_bytes());
                        batch.extend(&*bytes);
                    }
                    assert!(batch.len() <= 16384);
                    if pack != Pack::Turn || Some(&i) == group.last() {
                        batches += 1;
                        let mut suffix = batch.as_slice();
                        while !suffix.is_empty() {
                            writes += 1;
                            let n = tx.write(suffix).unwrap();
                            assert_ne!(n, 0);
                            suffix = &suffix[n..];
                        }
                        batch.clear();
                    }
                }
                tx.flush().unwrap();
                for &i in group {
                    let before = calls.0.load(Relaxed);
                    mail[i].receipt.notify_one();
                    assert_eq!(calls.0.load(Relaxed), before + 1);
                    assert_eq!(children[i].as_mut().poll(cx).is_ready(), first + parts == 3);
                    polls += 1;
                }
            }
        }
    }
    let stats = measured.change();
    let wakes = calls.0.load(Relaxed);
    eprintln!("{pack:?} ready={ready} wakes={wakes} polls={polls} turns={turns} writes={writes} allocations={} reallocations={}", stats.allocations, stats.reallocations);
    assert_eq!(wakes, 300 / parts);
    assert_eq!(polls, 100 + wakes);
    assert_eq!(batches, if pack == Pack::Turn { turns } else { wakes });
    tx.shutdown(Shutdown::Write).unwrap();
    let mut wire = vec![];
    rx.read_to_end(&mut wire).unwrap();
    check(&wire);
    wire
}

// Recover terminal offsets from the actual output, independently of the write loop.
fn short_flushes(wire: &[u8]) {
    let mut ends = [0; 10];
    let mut pos = 0;
    for end in &mut ends {
        loop {
            let flags = wire[pos + 4];
            pos += 9 + usize::from(wire[pos + 2]);
            if flags & 1 != 0 {
                *end = pos;
                break;
            }
        }
    }
    let batch = &wire[..pos];
    let mut delayed = 0;
    let mut worst = 0;
    for cut in 0..=pos {
        let mut sink = vec![0; pos];
        let mut prefix = &mut sink[..cut];
        let n = prefix.write(batch).unwrap();
        prefix.flush().unwrap();
        let complete = ends.partition_point(|&end| end <= n);
        assert_eq!(complete, cut / 92);
        let shared = if n == pos { ends.len() } else { 0 };
        delayed += usize::from(complete > shared);
        worst = worst.max(complete - shared);
        sink[n..].copy_from_slice(&batch[n..]);
        assert_eq!(sink, batch);
    }
    eprintln!(
        "flush cuts={} shared receipt delays={delayed} worst={worst}",
        pos + 1
    );
    assert_eq!((pos, delayed, worst), (920, 828, 9));
}

#[test]
fn output_at_100_streams() {
    for ready in [100, 2, 1] {
        let control = replay(Pack::Reply, ready);
        let turn = replay(Pack::Turn, ready);
        assert_eq!(turn, control);
        if ready == 100 {
            short_flushes(&turn);
        }
        replay(Pack::Frame, ready);
    }
}
