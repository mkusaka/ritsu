// The condition, registration count and FIFO share the queue mutex.
// Condvar wait releases it only after the receiver is enrolled.
macro_rules! sleeper_steps {
    ($emit:ident) => {
        $emit! {
            fn enroll(count:&mut usize,used:usize,closed:bool)->bool {
                if closed || used>0 {
                    false
                } else {
                    *count+=1;
                    true
                }
            }
            fn resume(count:&mut usize) {
                *count-=1;
            }
            fn signal(count:usize)->bool {
                count>0
            }
        }
    };
}
