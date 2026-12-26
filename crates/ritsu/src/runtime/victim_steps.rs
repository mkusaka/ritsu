// One priority lane per source, advanced only on wrapping the victim ring.
// Every worker is constructed with the same positive lane count.
macro_rules! victim_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn next_victim(peer:usize,lane:usize,workers:usize,lanes:usize)->(usize,usize) {
                if peer + 1 < workers {
                    (peer + 1,lane)
                } else if lane + 1 < lanes {
                    (0,lane + 1)
                } else {
                    (0,0)
                }
            }
            fn probe_lane(first:usize,step:usize)->usize {
                if step == 0 {
                    first
                } else if step <= first {
                    step - 1
                } else {
                    step
                }
            }
        }
    }
}
