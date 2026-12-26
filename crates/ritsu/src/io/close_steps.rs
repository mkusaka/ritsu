// Probe one byte at the limit to distinguish exact EOF from overflow.
macro_rules! close_steps {
    ($emit:ident) => {
        $emit! {
            fn close_window(left:usize)->usize {
                if left==0 {1} else if left<1024 {left} else {1024}
            }
            fn close_progress(left:&mut usize,n:usize)->Option<bool> {
                if n>close_window(*left) || n>*left {return None;}
                *left-=n;
                Some(n==0)
            }
        }
    };
}
