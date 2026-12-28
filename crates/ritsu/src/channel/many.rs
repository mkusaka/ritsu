use super::{wake_committed, Consumers, Receiver, SingleReceiver};

impl<T> Receiver<T> {
    /// Append up to `limit` oldest values to `out` and return the number added.
    /// Zero limit returns immediately. Otherwise wait for one value, returning
    /// zero only when closed and drained. Never wait to fill the batch.
    ///
    /// The first value competes like [`Self::recv`]. While open, extra values
    /// exclude the share of each receiver that already lost a retry. Keeping
    /// a woken future can hold up one value, not `limit`. Dropping it before
    /// completion passes on its turn and changes neither `out` nor the FIFO.
    pub async fn recv_many(&self, out: &mut Vec<T>, limit: usize) -> usize {
        self.0.many::<false>(out, limit).await
    }
}

impl<T> SingleReceiver<T> {
    /// Append up to `limit` oldest values and return the number added. Wait
    /// for one, not the whole batch. Zero means zero limit (immediate) or
    /// closed and drained. Cancellation takes nothing and leaves `out` intact.
    pub async fn recv_many(&mut self, out: &mut Vec<T>, limit: usize) -> usize {
        self.0.many::<true>(out, limit).await
    }
}

impl<T> Consumers<T> {
    async fn many<const ONE: bool>(&self, out: &mut Vec<T>, limit: usize) -> usize {
        if limit == 0 {
            return 0;
        }
        let mut receive = self.recv::<ONE>();
        let (count, writer) = std::future::poll_fn(|cx| {
            receive.retry(cx, |shared, state, (), _| {
                // Only the first pop can cross from full to non-full and
                // start the writer chain. It may consume our own reservation.
                let Ok((first, writer)) = shared.pop(state) else {
                    return (0, None);
                };
                let left = state.queue.len();
                let free = if state.closed {
                    left
                } else {
                    state.readers.unreserved(left)
                };
                let extra = free.min(limit - 1);
                out.reserve(1 + extra);
                out.push(first);
                if extra != 0 {
                    out.extend(state.queue.drain(..extra));
                    shared.hint.publish(shared.limit, left - extra);
                }
                (1 + extra, writer)
            })
        })
        .await;
        if let Some(wake) = writer {
            wake_committed(wake);
        }
        count
    }
}
