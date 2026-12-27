// The cursor names the next tick. Wrap by subtraction so that even
// near u64::MAX a valid deadline never needs now + width.
macro_rules! wheel_steps {
    ($emit:ident) => {
        $emit! {
            fn bucket(cursor: usize, width: usize, delta: usize) -> usize {
                let tail = width - cursor;
                if delta < tail { cursor + delta } else { delta - tail }
            }
            fn schedule(now: u64, deadline: u64, cursor: usize, width: usize) -> Option<usize> {
                if deadline <= now || deadline - now > width as u64 {
                    None
                } else {
                    Some(bucket(cursor, width, (deadline - now - 1) as usize))
                }
            }
            enum Migration { Later, Due, Near(usize) }
            fn migration(now:u64,tick:u64,cursor:usize,width:usize)->Migration {
                if tick<=now { Migration::Due }
                else {
                    match schedule(now,tick,cursor,width) {
                        None=>Migration::Later,
                        Some(index)=>Migration::Near(index),
                    }
                }
            }
            fn distance(cursor:usize,width:usize,index:usize)->usize {
                if index>=cursor {index-cursor+1} else {width-cursor+index+1}
            }
            fn ranges(c: usize, w: usize, n: usize) -> (usize, usize) {
                let first = if n < w - c { n } else { w - c };
                (c + first, n - first)
            }
            fn mask(bits: u64, lo: usize, hi: usize) -> u64 {
                bits & (u64::MAX << lo) & (u64::MAX >> (64 - hi))
            }
            fn visits(now: u64, target: u64, width: usize) -> usize {
                if target <= now { 0 }
                else if target - now >= width as u64 { width }
                else { (target - now) as usize }
            }
        }
    };
}
