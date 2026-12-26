//! Seven-slot tickets delivered to a single LocalExecutor owner.
//! The fixed root waker belongs to this run_until for its entire lifetime.
#[cfg(target_has_atomic = "64")]
mod probe {
    use ritsu::LocalExecutor;
    use std::{
        collections::VecDeque,
        future::poll_fn,
        sync::{Arc, Mutex, OnceLock},
        task::{Poll, Waker},
        thread,
        time::Instant,
    };
    use verus_memory::tickets::{channel, CAPACITY};

    const PER_PRODUCER: usize = 4096;
    fn run(
        producers: usize,
        push: impl Fn(u8) -> bool + Sync,
        mut pop: impl FnMut() -> Option<u8>,
    ) -> u128 {
        let ex = LocalExecutor::new();
        let ready = OnceLock::<Waker>::new();
        let mut next = vec![0usize; producers];
        let mut received = 0;
        let start = Instant::now();
        thread::scope(|scope| {
            let (push, ready) = (&push, &ready);
            for p in 0..producers {
                scope.spawn(move || {
                    let waker = ready.wait();
                    for i in 0..PER_PRODUCER {
                        let value = (p * 32 + i % 32) as u8;
                        while !push(value) {
                            thread::yield_now();
                        }
                        waker.wake_by_ref();
                    }
                });
            }
            ex.run_until(poll_fn(|cx| {
                let waker = ready.get_or_init(|| cx.waker().clone());
                assert!(waker.will_wake(cx.waker()));
                while let Some(value) = pop() {
                    let progress = &mut next[(value / 32) as usize];
                    assert_eq!(value % 32, (*progress % 32) as u8);
                    *progress += 1;
                    received += 1;
                }
                if received == producers * PER_PRODUCER {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            }));
        });
        assert!(next.iter().all(|n| *n == PER_PRODUCER));
        start.elapsed().as_nanos()
    }

    pub fn measure() {
        println!("producers,round,tickets,mutex_ns,cas_ns");
        for n in [1, 2, 4, 8] {
            for round in 0..=7 {
                let locked = || {
                    let fifo = Arc::new(Mutex::new(VecDeque::with_capacity(CAPACITY)));
                    run(
                        n,
                        |v| {
                            let mut q = fifo.lock().unwrap();
                            if q.len() == CAPACITY {
                                false
                            } else {
                                q.push_back(v);
                                true
                            }
                        },
                        || fifo.lock().unwrap().pop_front(),
                    )
                };
                let packed = || {
                    let (tx, mut rx) = channel();
                    run(n, |v| tx.try_send(v).is_ok(), || rx.try_recv().ok())
                };
                let (a, b) = if round % 2 == 0 {
                    (locked(), packed())
                } else {
                    let b = packed();
                    (locked(), b)
                };
                if round > 0 {
                    println!("{n},{round},{},{a},{b}", n * PER_PRODUCER);
                }
            }
        }
    }
}

#[cfg(target_has_atomic = "64")]
fn main() {
    probe::measure();
}
#[cfg(not(target_has_atomic = "64"))]
fn main() {
    eprintln!("This example requires native 64-bit atomic operations.");
}
