// Move writer and partial chunk together. Only Lease::drop returns them.
macro_rules! port_steps {
    ($emit:ident) => {
        $emit! {
            fn take_port<P>(slot: &mut Option<P>) -> Option<P> {
                slot.take()
            }
            fn restore_port<P>(slot: &mut Option<P>, held: &mut Option<P>) {
                *slot = held.take();
            }
        }
    };
}
