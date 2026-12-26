//! The wrapper shared by every integration.
use ritsu::io::PollState;

/// Gives a Ritsu stream or stream half the I/O traits of the enabled
/// features: `futures_io`, `tokio::io` and `hyper::rt`.
///
/// The wrapper stores the wait registrations. A pending call has transferred
/// nothing, and dropping the wrapper cancels its waits. Flush, close and
/// shutdown forward to the stream. On sockets flush does nothing, and close and
/// shutdown send EOF without waiting for the peer. One task can read while another writes
/// through the split helpers of either ecosystem, or through a wrapper for
/// each half of [Stream::into_split](ritsu::io::Stream::into_split).
#[derive(Debug)]
pub struct Compat<T> {
    pub(crate) inner: T,
    pub(crate) state: PollState,
    // hyper offers uninitialized memory. Read into this buffer first.
    #[cfg(feature = "hyper")]
    pub(crate) scratch: Vec<u8>,
}

impl<T> Compat<T> {
    /// Wrap a stream. This does not allocate.
    pub fn new(inner: T) -> Self {
        Self {
            inner,
            state: PollState::new(),
            #[cfg(feature = "hyper")]
            scratch: Vec::new(),
        }
    }

    /// Borrow the stream, for example to read its address.
    pub fn get_ref(&self) -> &T {
        &self.inner
    }

    /// Borrow the stream mutably.
    pub fn get_mut(&mut self) -> &mut T {
        &mut self.inner
    }

    /// Return the stream and cancel pending waits. No data is lost because
    /// the wrapper never reads ahead.
    pub fn into_inner(self) -> T {
        self.inner
    }
}
