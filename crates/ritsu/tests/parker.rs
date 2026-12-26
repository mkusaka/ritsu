use ritsu::primitives::Parker;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Barrier,
    },
    thread,
    time::Duration,
};

const ROUNDS: usize = if cfg!(miri) { 8 } else { 512 };

#[test]
fn repeated_timeout_races_never_lose_or_duplicate_a_signal() {
    let mut owner = Parker::new();
    let wake = owner.unparker();
    let barrier = Arc::new(Barrier::new(2));
    let peer = barrier.clone();
    let sender = thread::spawn(move || {
        for _ in 0..ROUNDS {
            peer.wait();
            wake.unpark();
            peer.wait();
        }
    });
    for _ in 0..ROUNDS {
        barrier.wait();
        let in_time = owner.park_timeout(Duration::ZERO);
        barrier.wait();
        let buffered = owner.park_timeout(Duration::ZERO);
        assert_ne!(in_time, buffered);
        assert!(!owner.park_timeout(Duration::ZERO));
    }
    sender.join().unwrap();
}

#[test]
fn ping_pong_publishes_the_latest_write() {
    let mut receiver = Parker::new();
    let mut sender = Parker::new();
    let ready = receiver.unparker();
    let ack = sender.unparker();
    let value = Arc::new(AtomicUsize::new(0));
    let publish = value.clone();
    let producer = thread::spawn(move || {
        for i in 1..=ROUNDS {
            publish.store(i, Ordering::Relaxed);
            ready.unpark();
            sender.park();
        }
    });
    for i in 1..=ROUNDS {
        receiver.park();
        assert_eq!(value.load(Ordering::Relaxed), i);
        ack.unpark();
    }
    producer.join().unwrap();
}
