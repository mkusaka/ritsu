// Both adapters reject offsets with special signed meanings and counts
// that cannot be represented by one signed completion.
#[allow(unused_macros)]
macro_rules! submission_bounds {
    ($emit:ident) => {
        $emit! {
            pub(crate) fn supported(offset:u64,len:usize)->bool {
                offset<=i64::MAX as u64 && len<=i32::MAX as usize
            }
        }
    };
}

#[allow(unused_macros)]
macro_rules! submission_steps {
    ($emit:ident) => {
        $emit! {
            struct EntryPlan {
                base:*mut u8,
                len:u32,
                offset:u64,
                token:u64,
                write:bool,
            }
            fn plan(base:*mut u8,len:usize,offset:u64,token:u64,write:bool)->Option<EntryPlan> {
                if len==0 || !supported(offset,len) || token==u64::MAX {
                    None
                } else {
                    Some(EntryPlan {base,len:len as u32,offset,token,write})
                }
            }
        }
    };
}
