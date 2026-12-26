// Verus supplies view and permission arguments after the operation.
// Keep both swaps and the notification point in production order.
macro_rules! request_rescan {
    ($latch:expr, $notify:expr $(, $permission:expr)*) => {{
        let result = $latch.swap(true, Ordering::AcqRel $(, $permission)*);
        (result, $notify)
    }};
}

macro_rules! take_rescan {
    ($latch:expr $(, $permission:expr)*) => {
        $latch.swap(false, Ordering::Acquire $(, $permission)*)
    };
}
