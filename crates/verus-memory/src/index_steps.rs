// Marker bit lives in the ticket byte, never in a side table. The CAS
// updates count and the entire surviving sequence at the same instant.
macro_rules! index_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn offer(b: [u8; 8], id: u8, local: bool) -> ([u8; 8], bool) {
                if id >= 128 || b[7] >= 7 {
                    (b, false)
                } else {
                    let ticket = if local { id + 128 } else { id };
                    (append(b, ticket), true)
                }
            }
            fn owner(b: [u8; 8]) -> ([u8; 8], Option<u8>) {
                if b[7] == 0 || b[7] == 8 {
                    (b, None)
                } else {
                    let id = if b[0] >= 128 { b[0] - 128 } else { b[0] };
                    (remove(b), Some(id))
                }
            }
            fn victim(b: [u8; 8]) -> Option<usize> {
                let n = b[7];
                if n >= 8 { None }
                else if n >= 7 && b[6] < 128 { Some(6) }
                else if n >= 6 && b[5] < 128 { Some(5) }
                else if n >= 5 && b[4] < 128 { Some(4) }
                else if n >= 4 && b[3] < 128 { Some(3) }
                else if n >= 3 && b[2] < 128 { Some(2) }
                else if n >= 2 && b[1] < 128 { Some(1) }
                else if n >= 1 && b[0] < 128 { Some(0) }
                else { None }
            }
            fn thief(b: [u8; 8]) -> ([u8; 8], Option<u8>) {
                match victim(b) {
                    None => (b, None),
                    Some(i) => ([
                        if i == 0 { b[1] } else { b[0] },
                        if i <= 1 { b[2] } else { b[1] },
                        if i <= 2 { b[3] } else { b[2] },
                        if i <= 3 { b[4] } else { b[3] },
                        if i <= 4 { b[5] } else { b[4] },
                        if i <= 5 { b[6] } else { b[5] },
                        0, b[7] - 1
                    ], Some(b[i])),
                }
            }
        }
    };
}

// The rejection path linearizes at the initial observation. Changed
// words require a successful CAS before exposing the computed result.
#[allow(unused_macros)] // Imported by transition-only proof targets as well.
macro_rules! index_attempt {
    ($current:expr, $next:expr, $response:expr, $cas:expr) => {
        if $next == $current {
            Ok($response)
        } else {
            match $cas {
                Ok(_) => Ok($response),
                Err(actual) => Err(actual),
            }
        }
    };
}
