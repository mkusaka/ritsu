include!("arena_id.rs");

fn claim_identifier(counter: &AtomicUsize) -> Option<usize> {
    let mut id = counter.load(Ordering::Relaxed);
    loop {
        match issue_id!(
            id,
            next,
            counter.compare_exchange(id, next, Ordering::Relaxed, Ordering::Relaxed)
        ) {
            Ok(grant) => return grant,
            Err(actual) => id = actual,
        }
    }
}
