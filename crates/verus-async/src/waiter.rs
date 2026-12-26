// Hand callbacks to the caller so arbitrary user code runs outside the lock.
macro_rules! waiter_transitions {
    ($wrapper:ident) => {
        $wrapper! {
            pub fn register<W>(cell: &mut Option<W>, observer: W) -> Option<W> {
                let mut old = Some(observer);
                std::mem::swap(cell, &mut old);
                old
            }
            pub fn claim<W>(cell: &mut Option<W>) -> Option<W> {
                let mut old = None;
                std::mem::swap(cell, &mut old);
                old
            }
        }
    };
}
