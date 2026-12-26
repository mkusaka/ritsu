// The stable and Verus frontends receive the same item definitions.
#[doc(hidden)]
#[macro_export]
macro_rules! slot_transitions {
    ($wrapper:ident) => {
        $wrapper! {
            enum Slot<T> {
                Empty,
                Full(T),
                Closed,
            }

            /// Why a take returned no value.
            #[derive(Debug, PartialEq, Eq)]
            pub enum TryTakeError {
                /// The publisher may still commit a value.
                Empty,
                /// The publisher abandoned the slot or the result was already taken.
                Closed,
            }

            fn publish<T>(slot: &mut Slot<T>, value: T) -> Result<(), T> {
                match slot {
                    Slot::Empty => {
                        *slot = Slot::Full(value);
                        Ok(())
                    }
                    _ => Err(value),
                }
            }

            fn take<T>(slot: &mut Slot<T>) -> Result<T, TryTakeError> {
                match close(slot) {
                    Slot::Empty => {
                        *slot = Slot::Empty;
                        Err(TryTakeError::Empty)
                    }
                    Slot::Full(value) => Ok(value),
                    Slot::Closed => Err(TryTakeError::Closed),
                }
            }

            fn close<T>(slot: &mut Slot<T>) -> Slot<T> {
                let mut previous = Slot::Closed;
                std::mem::swap(slot, &mut previous);
                previous
            }
        }
    };
}
