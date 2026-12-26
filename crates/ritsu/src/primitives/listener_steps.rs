// next_ticket rejects MAX, so the ready sentinel never aliases a live key.
// No observer is invoked or destroyed while the queue mutex is held.
macro_rules! listener_steps {
    ($emit:ident) => {
        $emit! {
            fn listening(ticket: u128) -> bool {
                ticket != u128::MAX
            }

            fn poll_listener<W>(queue: &mut BTreeMap<u128,W>, ticket: &mut u128, next: W) -> Result<W,W> {
                match refresh(queue, *ticket, next) {
                    Ok(old) => Ok(old),
                    Err(unused) => {
                        *ticket = u128::MAX;
                        Err(unused)
                    }
                }
            }
        }
    };
}
