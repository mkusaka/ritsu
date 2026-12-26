macro_rules! reset_steps {
    ($emit:ident) => {
        $emit! {
            fn enter<W>(queue: &mut BTreeMap<u128,Option<W>>, next: &mut u128, raised: bool) -> u128 {
                if raised { u128::MAX } else { book(queue, next, None) }
            }

            fn raise<W>(queue: &mut BTreeMap<u128,W>, raised: &mut bool) -> Option<BTreeMap<u128,W>> {
                if *raised { return None; }
                *raised = true;
                Some(detach(queue))
            }

            fn reset_flag(raised: &mut bool) -> bool {
                let old = *raised;
                *raised = false;
                old
            }

            fn take_signal(free: &mut usize) -> bool {
                if *free == 0 { return false; }
                *free -= 1;
                true
            }

            fn merge_signal(coalesce: bool, free: usize) -> bool {
                coalesce && free != 0
            }
        }
    };
}
