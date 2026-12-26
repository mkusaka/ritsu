// Failure must be visible before this worker can open the latch.
macro_rules! worker_error_steps {
    ($emit:ident) => {
        $emit! {
            fn depart<R>(flag:&AtomicBool,failed:bool,finish:impl FnOnce()->R)->R {
                if failed {flag.store(true,Ordering::Release);}
                finish()
            }
            fn failed_worker(flag:&AtomicBool)->bool {
                flag.load(Ordering::Acquire)
            }
        }
    };
}
