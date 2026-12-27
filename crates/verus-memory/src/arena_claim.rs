include!("arena_id.rs");

macro_rules! arena_claim {
    ($emit:ident) => {
        $emit! {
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
        }
    };
}
