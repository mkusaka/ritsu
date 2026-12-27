// Advisory only. Publishing data to the receiver still requires the
// channel lock. Neither sampling nor backoff can authorize progress.
macro_rules! occupancy_steps {
    ($emit:ident) => {
        $emit! {
            fn sample_occupancy(limit:usize,used:usize)->Option<bool> {
                if limit==1 { Some(used!=0) } else { None }
            }
            fn store_hint(slot:&AtomicBool,occupied:bool) {
                slot.store(occupied, Ordering::Relaxed);
            }
            fn load_hint(slot:&AtomicBool)->bool {
                slot.load(Ordering::Relaxed)
            }
        }
    };
}
