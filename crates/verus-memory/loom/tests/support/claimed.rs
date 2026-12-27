// Exercise the same private cut in the boxed and inline transports.
// Each test module defines ClaimedQueue with the same owned payload.
#[test]
fn suspended_thief_keeps_the_only_reusable_credit() {
    use super::{thread, Arc};
    loom::model(|| {
        let q = Arc::new(ClaimedQueue::new());
        for value in 0..6 {
            q.try_push_local(Box::new(value)).unwrap();
        }
        let original = Box::new(7);
        let prior = std::ptr::from_ref(original.as_ref());
        q.try_push(original).unwrap();

        // The winner has acquired a ticket but has not touched the cell.
        let index = q.0.fifo.try_steal_oldest().unwrap() as usize;
        assert_eq!(q.len(), 6);
        assert_eq!(mask(&q), 0);
        assert!(q.try_steal().is_none());
        let next = q.try_push(Box::new(7)).unwrap_err();
        let replacement = std::ptr::from_ref(next.as_ref());
        assert_ne!(prior, replacement);

        let producer = q.clone();
        let push = thread::spawn(move || producer.try_push(next));
        let first = q.0.release(index);
        let second = match push.join().unwrap() {
            Ok(()) => q.try_steal().unwrap(),
            Err(value) => value,
        };
        assert_eq!(std::ptr::from_ref(first.as_ref()), prior);
        assert_eq!(std::ptr::from_ref(second.as_ref()), replacement);
        assert_eq!(mask(&q), 1 << index);
        assert!(q.close());
        for value in 0..6 {
            assert_eq!(*q.try_pop().unwrap(), value);
        }
        assert!(q.is_empty());
        assert_eq!(mask(&q), 255);
    });
}
