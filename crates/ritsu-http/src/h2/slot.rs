//! All transitions run under the mailbox lock. Close wins even against a late publisher.
#[derive(Debug)]
pub(super) enum Slot<T> {
    Empty,
    Ready(T),
    Sending,
    Flushed,
    Closed,
}
impl<T> Slot<T> {
    pub(super) fn publish(&mut self, item: T) -> Result<(), T> {
        if !matches!(self, Self::Empty) {
            return Err(item);
        }
        *self = Self::Ready(item);
        Ok(())
    }
    pub(super) fn take(&mut self) -> Option<T> {
        if !matches!(self, Self::Ready(_)) {
            return None;
        }
        let Self::Ready(item) = std::mem::replace(self, Self::Sending) else {
            unreachable!()
        };
        Some(item)
    }
    pub(super) fn flush(&mut self) {
        if matches!(self, Self::Sending) {
            *self = Self::Flushed
        }
    }
    // Only END_STREAM uses this slot. Keep success distinct from abandonment on drop.
    pub(super) fn receipt(&self) -> Result<bool, ()> {
        match self {
            Self::Closed => Err(()),
            Self::Flushed => Ok(true),
            _ => Ok(false),
        }
    }
    pub(super) fn close(&mut self) -> Self {
        std::mem::replace(self, Self::Closed)
    }
}
