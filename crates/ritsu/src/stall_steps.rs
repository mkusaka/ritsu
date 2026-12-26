// Retrying after an interrupt spends the original budget.
macro_rules! stall_steps {
    ($emit:ident) => {
        $emit! {
            fn stall_remaining(limit:u64,elapsed:u64)->Option<u64> {
                if elapsed>=limit {None} else {Some(limit-elapsed)}
            }
        }
    };
}
macro_rules! stall_reset {
    ($emit:ident) => {
        $emit! {
            fn reset_after_progress(before:usize,after:usize)->bool {
                after!=0 && after<before
            }
        }
    };
}
