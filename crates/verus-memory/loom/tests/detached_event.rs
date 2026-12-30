//! Concurrent broadcast and withdrawal on the shared event queue.
use loom::sync::{Arc, Mutex};
use loom::thread;

#[allow(dead_code)]
#[path = "../../../ritsu/src/primitives/wait_steps.rs"]
mod wait_steps;
use wait_steps::*;
#[allow(dead_code)]
#[path = "../../../ritsu/src/primitives/listener_steps.rs"]
mod listener_steps;
use listener_steps::{listening, poll_listener};
#[allow(dead_code)]
#[path = "../../../ritsu/src/primitives/inline_event_steps.rs"]
mod inline_event_steps;
use inline_event_steps::*;

#[derive(Default)]
struct Queue {
    head: Head<Option<u8>>,
    tail: Tail<Option<u8>>,
    next: u128,
}

impl Queue {
    fn register(&mut self, value: u8) -> u128 {
        let mut key = subscribe_event(&mut self.head, &mut self.tail, &mut self.next, None);
        let prior = refresh_event(&mut self.head, &mut self.tail, &mut key, Some(value));
        assert_eq!(prior, Ok(None));
        key
    }
}

fn broadcast(queue: &Mutex<Queue>) -> Vec<u8> {
    let (head, tail) = {
        let mut guard = queue.lock().unwrap();
        let Queue { head, tail, .. } = &mut *guard;
        detach_event(head, tail)
    };
    // Callback dispatch runs after unlock and can overlap a second batch.
    thread::yield_now();
    head.into_iter()
        .map(|(_, value)| value)
        .chain(tail.into_values())
        .flatten()
        .collect()
}

#[test]
fn detached_callback_cannot_be_reclaimed_by_a_stale_ticket() {
    loom::model(|| {
        let mut initial = Queue::default();
        initial.register(1);
        let mut peer = initial.register(2);
        let queue = Arc::new(Mutex::new(initial));
        let other = queue.clone();
        let dispatch = thread::spawn(move || broadcast(&other));
        let mut disposed = Vec::new();
        {
            let mut guard = queue.lock().unwrap();
            let Queue { head, tail, .. } = &mut *guard;
            match refresh_event(head, tail, &mut peer, Some(3)) {
                Ok(old) => {
                    assert_eq!(old, Some(2));
                    disposed.push(2);
                }
                Err(unused) => {
                    assert_eq!(unused, Some(3));
                    assert!(!listening(peer));
                    disposed.push(3);
                }
            }
        }
        queue.lock().unwrap().register(4);
        if listening(peer) {
            let mut guard = queue.lock().unwrap();
            let Queue { head, tail, .. } = &mut *guard;
            if let Some(value) = cancel_event(head, tail, peer) {
                assert_eq!(value, Some(3));
                disposed.push(3);
            }
        }
        let nested = broadcast(&queue);
        let first = dispatch.join().unwrap();
        for batch in [&first, &nested] {
            assert!(batch.windows(2).all(|pair| pair[0] < pair[1]));
        }
        let mut delivered = first;
        delivered.extend(nested);
        assert!(delivered.contains(&1));
        assert!(delivered.contains(&4));
        delivered.extend(disposed);
        delivered.sort_unstable();
        assert_eq!(delivered, [1, 2, 3, 4]);
        assert!(broadcast(&queue).is_empty());
    });
}
