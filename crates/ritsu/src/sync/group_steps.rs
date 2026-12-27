// A barrier's current participants are exactly its pending registrations.
// The last arrival detaches the round. Later rounds use fresh keys.
macro_rules! group_steps {
    ($emit:ident) => {
        $emit! {
            fn leave_group(ticket:&mut Option<u128>) -> Option<u128> {
                ticket.take()
            }
            fn arrives_last(queued:usize, target:usize, registered:bool) -> bool {
                !registered && queued == target - 1
            }
            fn add_work(remaining:&mut usize) -> bool {
                if *remaining==usize::MAX { return false; }
                *remaining+=1;
                true
            }
            fn finish_work(remaining:&mut usize) -> bool {
                if *remaining==0 { return false; }
                *remaining-=1;
                *remaining==0
            }
            fn work_ready(remaining:usize, registered:bool) -> bool {
                // If still present, poll_retry refreshes in place first.
                // A missing live key belongs to a completed generation.
                registered || remaining==0
            }
        }
    };
}
