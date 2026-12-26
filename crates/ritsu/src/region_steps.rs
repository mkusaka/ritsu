// Eight words per region, seven physical slots per word. Empty regions
// can be skipped through their end or the end of this scan, whichever
// comes first. Only an owner changes the occupied count.
macro_rules! region_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn claim_region(occupied:&mut usize) {
                *occupied+=1;
            }
            fn release_region(occupied:&mut usize) {
                *occupied-=1;
            }
            fn skip_region(shard:usize,count:usize,budget:usize)->(usize,usize) {
                let width=8-shard%8;
                let tail=count-shard;
                let run=if width<tail {width} else {tail};
                let skip=if run<budget {run} else {budget};
                let next=if shard+skip==count {0} else {shard+skip};
                (next,budget-skip)
            }
        }
    };
}
