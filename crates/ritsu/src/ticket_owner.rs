// The AcqRel gate uses the previous byte returned by the RMW. Keep
// publication and quarantine decisions identical in Rust, Loom and Verus.
macro_rules! gate_steps {
    ($wrapper:ident) => {
        $wrapper! {
            const IDLE: u8 = 0;
            const QUEUED: u8 = 1;
            const RETIRED: u8 = 2;

            fn publish_wake(previous: u8) -> bool {
                previous == IDLE
            }
            fn quarantine(previous: u8) -> bool {
                previous == QUEUED
            }
        }
    };
}

#[allow(unused_macros)]
macro_rules! owner_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn admit(free: &mut Vec<usize>) -> Option<usize> {
                free.pop()
            }

            fn finish_slot(id: usize, waiting: bool, live: &mut usize, free: &mut Vec<usize>) {
                *live -= 1;
                if !waiting {
                    free.push(id);
                }
            }

            fn discard_stale(id: usize, waiting: &mut bool, free: &mut Vec<usize>) -> bool {
                if *waiting {
                    *waiting = false;
                    free.push(id);
                    true
                } else {
                    false
                }
            }
        }
    };
}

// Wake, begin, retire. The weak-memory client imports this table.
#[allow(unused_macros)]
macro_rules! worker_gate_orders {
    ($emit:ident) => {
        $emit!(AcqRel, AcqRel, AcqRel);
    };
}
