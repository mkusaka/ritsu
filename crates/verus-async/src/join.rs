// The executor and the proof harness expand the same generic slot operations.
// Return displaced values so callers can release their borrow before callbacks.
macro_rules! join_transitions {
    ($wrapper:ident) => {
        $wrapper! {
            /// The result of a task together with the waker of its observer.
            pub enum Slot<R, W> {
                /// No result yet, with the registered observer if any.
                Waiting(Option<W>),
                /// The result is available and has not been taken.
                Finished(R),
                /// The result was taken or the observer withdrew.
                Taken,
            }

            pub fn finish<R, W>(slot: &mut Slot<R, W>, result: R) -> Result<Option<W>, R> {
                match slot {
                    Slot::Waiting(current) => {
                        let mut waiter = None;
                        std::mem::swap(current, &mut waiter);
                        *slot = Slot::Finished(result);
                        Ok(waiter)
                    }
                    _ => Err(result),
                }
            }

            pub fn unregister<R, W>(slot: &mut Slot<R, W>) -> Option<W> {
                let mut previous = None;
                if let Slot::Waiting(current) = slot {
                    std::mem::swap(current, &mut previous);
                }
                previous
            }

            pub fn observe<R, W>(slot: &mut Slot<R, W>, next: Option<W>) -> (Slot<R, W>, Option<W>) {
                let mut previous = Slot::Taken;
                std::mem::swap(slot, &mut previous);
                match previous {
                    Slot::Waiting(_) => {
                        *slot = Slot::Waiting(next);
                        (previous, None)
                    }
                    _ => (previous, next),
                }
            }
        }
    };
}
