// Shared by driver and proof.
macro_rules! readiness_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn next_token(previous: u64) -> Option<u64> {
                if previous == u64::MAX { None } else { Some(previous + 1) }
            }
            fn wait_if_registered<T>(listener: &mut Option<T>)->Option<T> {listener.take()}
            fn retry_interest<T,E>(listener:&mut Option<T>, failure:Option<E>) -> Result<Option<T>,E> {
                match failure {
                    Some(e) => Err(e),
                    None => Ok(wait_if_registered(listener)),
                }
            }
            fn retry_interrupted<E>(failure:Option<E>) -> Result<(),E> {
                match failure { Some(e) => Err(e), None => Ok(()) }
            }
            fn directions(read: bool, write: bool, end: bool) -> (bool, bool) {
                (read || end, write || end)
            }
        }
    }
}

macro_rules! shutdown_steps {
    ($emit:ident) => {
        $emit! {
            fn may_stop(owners:usize,on_worker:bool,failed:bool)->bool{
                owners==2 && !on_worker && !failed
            }
            fn is_stop(token:u64)->bool{token==0}
        }
    };
}
