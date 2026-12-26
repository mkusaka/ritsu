// Publish the owner's result and move the entire observer set out
// in the same critical section. A late publisher cannot replace it.
macro_rules! exit_steps {
    ($emit:ident) => {
        $emit! {
            fn exit_signal<R,T>(status:&mut Option<R>,waiters:&mut Option<T>,result:R)->Option<T> {
                if status.is_some() {return None;}
                *status=Some(result);
                waiters.take()
            }
        }
    };
}

// A callback cannot drive a wait that requires its own return.
macro_rules! self_wait_steps {
    ($emit:ident) => {
        $emit! {
            fn self_wait(owner:bool,reaper:bool,outstanding:usize)->bool {
                owner || (reaper && outstanding!=0)
            }
        }
    };
}
