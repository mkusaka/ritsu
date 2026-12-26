// The total counts accepted writes, including short writes. Never accept
// a read while a previous chunk has an unwritten suffix.
macro_rules! copy_steps {
    ($emit:ident) => {
        $emit! {
            fn room(capacity:usize,total:u64)->usize {
                let left=u64::MAX-total;
                if (capacity as u64)>left {left as usize} else {capacity}
            }
            fn commit_write(start:&mut usize,end:usize,total:&mut u64,n:usize)->bool {
                if n==0 || n as u64>u64::MAX-*total {return false;}
                match advance(*start,end,n) {
                    Some(next)=>{*start=next; *total+=n as u64; true}
                    None=>false,
                }
            }
        }
    };
}
