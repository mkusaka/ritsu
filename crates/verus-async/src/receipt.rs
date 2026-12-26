// A pending observation must retain the right to withdraw. Observing a
// completed result retires that right without re-entering the control lock.
macro_rules! receipt_steps {
    ($wrapper:ident) => {
        $wrapper! {
            // Some(true) keeps the active route. Some(false) skips the
            // poll after cancellation. None requires a new worker waker.
            pub fn worker_plan<W>(worker:&Option<Option<W>>, same:bool) -> Option<bool> {
                match worker {
                    None => Some(false),
                    Some(Some(_)) if same => Some(true),
                    _ => None,
                }
            }

            // Return (keep registration, clone and recheck).
            pub fn registration_plan<R,W>(slot:&Slot<R,W>, same:bool) -> (bool,bool) {
                match slot {
                    Slot::Waiting(Some(_)) => (same,!same),
                    Slot::Waiting(None) => (false,true),
                    _ => (false,false),
                }
            }

            pub fn release_receipt<H,R,W>(handle:&mut Option<H>, observed:&Slot<R,W>) -> Option<H> {
                match observed {
                    Slot::Waiting(_) => None,
                    Slot::Finished(_) | Slot::Taken => handle.take(),
                }
            }
        }
    };
}
