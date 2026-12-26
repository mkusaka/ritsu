// A graceful seal leaves accepted values for draining. Last receiver
// destruction must detach every residual payload, even after prior seal.
macro_rules! retire_fifo {
    ($emit:ident) => {
        $emit! {
            fn close_fifo<T>(queue:&mut VecDeque<T>,closed:&mut bool,discard:bool)->(bool,Option<VecDeque<T>>){
                let changed=seal(closed);
                if discard {
                    let mut retired=VecDeque::new();
                    std::mem::swap(queue,&mut retired);
                    (changed,Some(retired))
                } else {
                    (changed,None)
                }
            }
        }
    };
}
