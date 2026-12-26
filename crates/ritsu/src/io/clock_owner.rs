// Selection and removal happen under the same lock as timer enrollment.
macro_rules! clock_owner {
    ($emit:ident) => {
        $emit! {
            fn detach_worker<T>(worker:&mut Option<T>,empty:bool,on_worker:bool)->Option<T> {
                if empty && !on_worker { worker.take() } else { None }
            }
            fn drives_clock(same_thread:Option<bool>)->bool {
                matches!(same_thread,Some(true))
            }
        }
    };
}
