// Called under the same lock as ticket removal. A selected but unfinished
// operation owns a retry, even when a competing caller took its capacity.
macro_rules! retry_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn retry_ready(writer: bool, closed: bool, used: usize, limit: usize) -> bool {
                closed || if writer { used < limit } else { used != 0 }
            }
            fn transfer_retry(removed: bool, ready: bool) -> bool {
                !removed && ready
            }
        }
    };
}
