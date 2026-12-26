// The total counts accepted writes, including short writes. Never accept
// a read while a previous chunk has an unwritten suffix.
macro_rules! copy_steps {
    ($emit:ident) => {
        $emit! {
            fn room(capacity:usize,total:u64,limit:u64)->usize {
                let left=limit-total;
                if (capacity as u64)>left {left as usize} else {capacity}
            }
            fn write_boundary(start:usize,end:usize,total:u64,target:u64)->usize {
                start+room(end-start,total,target)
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
