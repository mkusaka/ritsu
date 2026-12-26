// A hint may be stale in either direction. It controls only the number
// of probes before unconditional locked registration and recheck.
macro_rules! hint_steps {
    ($emit:ident) => {
        $emit! {
            fn probe_limit(misses: u16) -> u16 {
                if misses < 32 { 128 } else { 1 }
            }
            fn probe_again(left: u16, sending: bool, occupied: bool) -> u16 {
                if left == 0 || sending != occupied { 0 } else { left - 1 }
            }
            fn miss_count(misses: u16) -> u16 {
                if misses >= 16383 { 0 } else { misses + 1 }
            }
        }
    };
}
