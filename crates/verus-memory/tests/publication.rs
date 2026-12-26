use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use verus_memory::{oneshot, TryTakeError};

#[test]
fn pending_then_taken_then_closed() {
    let (tx, rx) = oneshot();
    assert_eq!(rx.try_take(), Err(TryTakeError::Empty));
    tx.publish(String::from("payload")).unwrap();
    assert_eq!(rx.try_take().unwrap(), "payload");
    assert_eq!(rx.try_take(), Err(TryTakeError::Closed));
}

#[test]
fn abandonment_is_observable_in_both_directions() {
    let (tx, rx) = oneshot::<u8>();
    drop(tx);
    assert_eq!(rx.try_take(), Err(TryTakeError::Closed));

    let (tx, rx) = oneshot();
    drop(rx);
    assert_eq!(tx.publish(42), Err(42));
}

#[test]
fn competing_takes_get_one_result() {
    let (tx, rx) = oneshot();
    tx.publish(42).unwrap();
    thread::scope(|scope| {
        let other = scope.spawn(|| rx.try_take());
        let results = [rx.try_take(), other.join().unwrap()];
        assert!(results.contains(&Ok(42)));
        assert!(results.contains(&Err(TryTakeError::Closed)));
    });
}

#[test]
fn racing_close_and_publish_drop_payload_once() {
    struct CountDrop(Arc<AtomicUsize>);

    impl Drop for CountDrop {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    let drops = Arc::new(AtomicUsize::new(0));
    let value = CountDrop(Arc::clone(&drops));
    let gate = Barrier::new(2);
    let (tx, rx) = oneshot();
    thread::scope(|scope| {
        scope.spawn(|| {
            gate.wait();
            drop(rx);
        });
        gate.wait();
        drop(tx.publish(value));
    });
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

#[test]
fn producer_can_transfer_a_non_copy_payload_between_threads() {
    let (tx, rx) = oneshot();
    thread::scope(|scope| {
        let producer = scope.spawn(|| tx.publish(vec![1, 2, 3]));
        producer.join().unwrap().unwrap();
        assert_eq!(rx.try_take(), Ok(vec![1, 2, 3]));
    });
}
