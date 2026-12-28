// The reply belongs to the precise pre-state returned by the CAS loop.
// The proof root supplies `valid`, `closed`, `len` and `changes`.
#[cfg_attr(verus_only, verus_spec(out =>
    requires valid(before),
    ensures out == if closed(before) { Err(SendError::Closed(ticket)) }
            else if len(before) == 7 { Err(SendError::Full(ticket)) } else { Ok(()) },
        out.is_ok() == changes(before, Request::Send(ticket)),
))]
fn send_status(before: [u8; 8], ticket: u8) -> Result<(), SendError> {
    match before[7] {
        0..=6 => Ok(()),
        7 => Err(SendError::Full(ticket)),
        _ => Err(SendError::Closed(ticket)),
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires valid(before),
    ensures out == if len(before) > 0 { Ok(before[0]) }
            else if closed(before) { Err(RecvError::Closed) } else { Err(RecvError::Empty) },
        out.is_ok() == changes(before, Request::Receive),
))]
fn receive_status(before: [u8; 8]) -> Result<u8, RecvError> {
    match before[7] {
        0 => Err(RecvError::Empty),
        8 => Err(RecvError::Closed),
        _ => Ok(before[0]),
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires valid(before),
    ensures out == changes(before, Request::Close),
))]
fn close_status(before: [u8; 8]) -> bool {
    before[7] < 8
}
