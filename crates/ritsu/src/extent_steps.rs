// The upper bound includes slots waiting for a stale ticket. Only a
// completely free executor can start a new interval at a lower bound.
macro_rules! extent_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn extend(extent:usize,shard:usize)->usize {
                if shard>=extent { shard+1 } else { extent }
            }
            fn sole_slot(free:usize,capacity:usize,live:bool,draining:bool)->bool {
                capacity>0 && free==capacity-1 && (live || draining)
            }
            fn sparse_scan(count:usize,capacity:usize,free:usize)->bool {
                count>32 && capacity-free<count
            }
            fn scan_extent(extent:usize,free:usize,capacity:usize)->usize {
                if free==capacity {0} else {extent}
            }
        }
    };
}
