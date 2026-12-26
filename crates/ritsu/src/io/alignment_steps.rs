macro_rules! alignment_steps {
    ($wrap:ident) => {
        $wrap! {
            fn allocation_size(size:usize,alignment:usize)->Option<usize>{
                if alignment==0 || size==0 || size>usize::MAX-(alignment-1) {
                    None
                } else {
                    Some(size+(alignment-1))
                }
            }
            fn align_start(address:usize,alignment:usize)->usize {
                let rem=address%alignment;
                if rem==0 {0} else {alignment-rem}
            }
        }
    };
}
