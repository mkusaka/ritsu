// The upper bound includes slots waiting for a stale ticket. Only a
// completely free executor can start a new interval at a lower bound.
macro_rules! extent_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn extend(extent:usize,shard:usize)->usize {
                if shard>=extent { shard+1 } else { extent }
            }
            fn scan_extent(extent:usize,free:usize,capacity:usize)->usize {
                if free==capacity {0} else {extent}
            }
        }
    };
}
