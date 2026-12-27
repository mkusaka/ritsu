// The owner reads this hint without taking the registry lock.
// Call set under the lock after each change of table length.
macro_rules! occupancy_access {
    ($emit:ident) => {
        $emit! {
            impl Occupancy {
                pub(crate) fn set(&self, registered: usize) {
                    self.0.store(registered, Ordering::Relaxed);
                }
                pub(crate) fn vacant(&self) -> bool {
                    self.0.load(Ordering::Relaxed) == 0
                }
            }
        }
    };
}
