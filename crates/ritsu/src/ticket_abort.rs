// The flag remains set until the last old signal reference disappears.
macro_rules! abort_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn request_abort(flag:&AtomicBool) {
                flag.store(true, Ordering::Release);
            }

            fn can_poll(flag:&AtomicBool)->bool {
                !flag.load(Ordering::Acquire)
            }
        }
    };
}
