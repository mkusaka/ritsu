use loom::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread,
};

include!("../../src/arena_claim.rs");
macro_rules! native_claim {
    ($claim:item) => {
        $claim
    };
}
arena_claim!(native_claim);

#[test]
fn concurrent_arena_creation_never_wraps_or_duplicates() {
    loom::model(|| {
        let counter = Arc::new(AtomicUsize::new(usize::MAX - 2));
        let remote = counter.clone();
        let first = thread::spawn(move || claim_identifier(&remote));
        let mut issued = [
            claim_identifier(&counter),
            claim_identifier(&counter),
            first.join().unwrap(),
        ];
        issued.sort_unstable();
        assert_eq!(issued, [None, Some(usize::MAX - 2), Some(usize::MAX - 1)]);
        assert_eq!(claim_identifier(&counter), None);
        assert_eq!(counter.load(Ordering::Relaxed), usize::MAX);
    });
}
