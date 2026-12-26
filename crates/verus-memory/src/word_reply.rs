// The reply belongs to the precise pre-state returned by the CAS loop.
macro_rules! word_reply {
    ($emit:ident) => {
        $emit! {
            fn send_status(before: [u8; 8], ticket: u8) -> Result<(), SendError> {
                match before[7] {
                    0..=6 => Ok(()),
                    7 => Err(SendError::Full(ticket)),
                    _ => Err(SendError::Closed(ticket)),
                }
            }
            fn receive_status(before: [u8; 8]) -> Result<u8, RecvError> {
                match before[7] {
                    0 => Err(RecvError::Empty),
                    8 => Err(RecvError::Closed),
                    _ => Ok(before[0]),
                }
            }
            fn close_status(before: [u8; 8]) -> bool {
                before[7] < 8
            }
        }
    };
}
