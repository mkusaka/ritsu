macro_rules! ring_budget_steps {
    ($emit:ident) => {
        $emit! {
            fn take_slots(free:&mut usize,n:usize)->bool {
                if n==0 || n>*free {return false;}
                *free-=n;
                true
            }
            fn refund_slots(free:&mut usize,n:usize) {
                *free+=n;
            }
            fn release_charge<T>(charge:&mut Option<T>,exited:bool,pending:usize)->Option<T> {
                if exited && pending==0 {charge.take()} else {None}
            }
        }
    };
}
