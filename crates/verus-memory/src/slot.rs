/// Called after publication or abandonment, outside the slot lock.
/// Implementations must return normally. Receivers recheck the slot
/// after registering because notifications need not be buffered.
pub trait Observer {
    /// React to a possible change of the slot.
    fn notify(&self);
}
impl Observer for () {
    fn notify(&self) {}
}
