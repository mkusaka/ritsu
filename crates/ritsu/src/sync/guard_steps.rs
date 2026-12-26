// Guard destruction must empty the guard before transferring the payload
// back to the mutex. Selection is performed after this transfer.
macro_rules! guard_steps {
    ($emit:ident) => {
        $emit! {
            fn restore_guard<T>(slot:&mut Option<T>,guard:&mut Option<T>) {
                restore(slot,guard.take().unwrap());
            }
        }
    };
}
