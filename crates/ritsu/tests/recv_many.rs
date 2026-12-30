use ritsu::channel::bounded;
use std::{
    future::Future,
    pin::{pin, Pin},
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
};

#[derive(Default)]
struct Signal(AtomicUsize);
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Relaxed);
    }
}

#[test]
fn reserves_the_whole_batch_in_one_growth() {
    let (tx, rx) = bounded(17);
    for n in 0..17 {
        tx.try_send(n).unwrap();
    }
    let mut out = Vec::new();
    assert_eq!(
        pin!(rx.recv_many(&mut out, 17)).poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(17)
    );
    // Reserving only the last 16 would force another growth on the final push.
    assert_eq!(out.capacity(), Vec::<i32>::with_capacity(17).capacity());
}

#[test]
fn overdue_readers_keep_their_share() {
    let (tx, rx) = bounded(4);
    let mut cx = Context::from_waker(Waker::noop());
    let mut old = pin!(rx.recv());
    assert!(old.as_mut().poll(&mut cx).is_pending());
    tx.try_send(0).unwrap();
    let mut out = vec![99];
    assert_eq!(
        pin!(rx.recv_many(&mut out, 32)).poll(&mut cx),
        Poll::Ready(1)
    );
    assert!(old.as_mut().poll(&mut cx).is_pending());
    for n in 1..=3 {
        tx.try_send(n).unwrap();
    }
    assert_eq!(
        pin!(rx.recv_many(&mut out, usize::MAX)).poll(&mut cx),
        Poll::Ready(2)
    );
    assert_eq!(out, [99, 0, 1, 2]);
    assert_eq!(old.as_mut().poll(&mut cx), Poll::Ready(Ok(3)));
}

#[test]
fn closing_and_writer_chain() {
    let (tx, rx) = bounded(2);
    let signal = Arc::new(Signal::default());
    let w = Waker::from(signal.clone());
    let mut cx = Context::from_waker(&w);
    let mut out = vec![0];
    let mut take =
        |n| pin!(rx.recv_many(&mut out, n)).poll(&mut Context::from_waker(Waker::noop()));
    assert_eq!(take(0), Poll::Ready(0));
    tx.try_send(1).unwrap();
    tx.try_send(2).unwrap();
    let mut a = pin!(tx.send(3));
    let mut b = pin!(tx.send(4));
    assert!(a.as_mut().poll(&mut cx).is_pending());
    assert!(b.as_mut().poll(&mut cx).is_pending());
    assert_eq!(take(9), Poll::Ready(2));
    assert_eq!(signal.0.load(Relaxed), 1);
    assert_eq!(a.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
    assert_eq!(signal.0.load(Relaxed), 2);
    assert_eq!(b.as_mut().poll(&mut cx), Poll::Ready(Ok(())));
    tx.close();
    assert_eq!(take(1), Poll::Ready(1));
    assert_eq!(take(9), Poll::Ready(1));
    assert_eq!(take(9), Poll::Ready(0));
    assert_eq!(out, [0, 1, 2, 3, 4]);
}

// One poll per runnable endpoint per round, senders first. Count channel
// operations only, stopping at the last payload, before teardown.
#[test]
fn counts() {
    for (s, r) in [(1, 1), (8, 1), (8, 8)] {
        for many in [false, true] {
            let (tx, rx) = bounded(128);
            let signals: Vec<_> = (0..s + r).map(|_| Arc::new(Signal::default())).collect();
            type Call<'a> = Pin<Box<dyn Future<Output = usize> + 'a>>;
            let mut calls: Vec<Option<Call<'_>>> = (0..s + r).map(|_| None).collect();
            let mut seen = vec![0; s + r];
            let (mut sent, mut received, mut polls, mut locks) = (0, 0, 0, 0);
            for _ in 0..5000 {
                for (i, call) in calls.iter_mut().enumerate() {
                    let fresh = call.is_none();
                    let wakes = signals[i].0.load(Relaxed);
                    if !fresh && wakes == seen[i] {
                        continue;
                    }
                    seen[i] = wakes;
                    if fresh {
                        *call = Some(if i < s {
                            if sent == 1000 {
                                continue;
                            }
                            sent += 1;
                            let send = tx.send(sent);
                            Box::pin(async move {
                                send.await.unwrap();
                                0
                            })
                        } else if many {
                            Box::pin(async { rx.recv_many(&mut Vec::with_capacity(32), 32).await })
                        } else {
                            Box::pin(async {
                                rx.recv().await.unwrap();
                                1
                            })
                        });
                    }
                    let w = Waker::from(signals[i].clone());
                    polls += 1;
                    locks += 1;
                    match call
                        .as_mut()
                        .unwrap()
                        .as_mut()
                        .poll(&mut Context::from_waker(&w))
                    {
                        Poll::Pending => locks += usize::from(fresh), // fast check and registration
                        Poll::Ready(n) => {
                            received += n;
                            *call = None;
                        }
                    }
                    if received == 1000 {
                        break;
                    }
                }
                if received == 1000 {
                    break;
                }
            }
            assert_eq!(received, 1000);
            let wakes: usize = signals.iter().map(|w| w.0.load(Relaxed)).sum();
            println!("{s}/{r} many={many}: {wakes} wakes {polls} polls {locks} locks");
        }
    }
}
