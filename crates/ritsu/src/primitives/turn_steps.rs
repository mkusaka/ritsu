// Hold the gate while probing the payload. A successful probe consumes
// the available turn before the gate opens to peers.
macro_rules! claim_turn {
    ($available:expr, $admit:expr, $charge:expr) => {{
        if !$available {
            None
        } else {
            match $admit {
                None => None,
                Some(value) => {
                    let charged = $charge;
                    assert!(charged);
                    Some(value)
                }
            }
        }
    }};
}
