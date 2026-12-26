// Priority probes choose the oldest movable ticket, leaving any
// pinned prefix to the owner and preserving the order of the suffix.
macro_rules! oldest_steps {
    ($emit:ident) => {
        $emit! {
            fn oldest_movable(b: [u8; 8]) -> Option<usize> {
                let n = b[7];
                if n >= 8 { None }
                else if n >= 1 && b[0] < 128 { Some(0) }
                else if n >= 2 && b[1] < 128 { Some(1) }
                else if n >= 3 && b[2] < 128 { Some(2) }
                else if n >= 4 && b[3] < 128 { Some(3) }
                else if n >= 5 && b[4] < 128 { Some(4) }
                else if n >= 6 && b[5] < 128 { Some(5) }
                else if n >= 7 && b[6] < 128 { Some(6) }
                else { None }
            }
        }
    };
}
