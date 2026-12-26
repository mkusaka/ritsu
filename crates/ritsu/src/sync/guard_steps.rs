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

// Guard access and direct lock access require an occupied slot.
// The public exclusive accessors retain their normal panic behavior
// if a forgotten guard permanently removed the value.
#[allow(unused_macros)]
macro_rules! guard_access {
    ($emit:ident) => {
        $emit! {
            fn view_slot<T>(slot:&Option<T>)->&T {slot.as_ref().unwrap()}
            fn edit_slot<T>(slot:&mut Option<T>)->&mut T {slot.as_mut().unwrap()}
            fn take_slot<T>(slot:Option<T>)->T {slot.unwrap()}
        }
    };
}
