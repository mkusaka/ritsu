// Both transports share closure, affinity and both thief policies.
macro_rules! transport_api {
    ($queue:ident, $value:ty) => {
        transport_api!(emit transport_api, $queue, $value);
    };
    (items $($item:item)*) => {
        $($item)*
    };
    (emit $emit:ident, $queue:ident, $value:ty) => {
        $emit! { items
        impl<T> Default for $queue<T> {
            fn default() -> Self {
                Self::new()
            }
        }
        impl<T> $queue<T> {
            /// Maximum number of items, including pushes and pops in progress.
            pub const CAPACITY: usize = 7;
            /// Create an empty, open queue.
            pub fn new() -> Self {
                Self(Transport::new())
            }
            /// Rejection returns the original value, including a racing close.
            pub fn try_push(&self, value: $value) -> Result<(), $value> {
                self.0.push(value, false)
            }
            /// This item can be removed only by try_pop or queue destruction.
            pub fn try_push_local(&self, value: $value) -> Result<(), $value> {
                self.0.push(value, true)
            }
            /// Claim the oldest published payload. Empty excludes pending publications.
            pub fn try_pop(&self) -> Option<$value> {
                self.0.fifo.try_pop().map(|i| self.0.release(i as usize))
            }
            /// Claim the newest movable payload before closure.
            pub fn try_steal(&self) -> Option<$value> {
                self.0.fifo.try_steal().map(|i| self.0.release(i as usize))
            }
            /// Claim the oldest movable payload before closure.
            pub fn try_steal_oldest(&self) -> Option<$value> {
                self.0
                    .fifo
                    .try_steal_oldest()
                    .map(|i| self.0.release(i as usize))
            }
            /// Stop publishing and stealing. Remaining items may be drained by try_pop.
            pub fn close(&self) -> bool {
                self.0.close()
            }
            /// Whether pushes and steals are rejected.
            pub fn is_closed(&self) -> bool {
                self.0.fifo.is_closed()
            }
            /// A snapshot counting published items only.
            pub fn len(&self) -> usize {
                self.0.fifo.len()
            }
            /// Whether no published item was queued at the time of the call.
            pub fn is_empty(&self) -> bool {
                self.0.fifo.is_empty()
            }
        }
        }
    };
}

// The reservation protects a vacant cell for placement and an
// occupied cell for removal. The adapter must not lose a success.
#[allow(unused_macros)]
macro_rules! leased_transfer {
    (place $exchange:expr) => {
        matches!($exchange, Ok(None))
    };
    (take $exchange:expr) => {
        match $exchange {
            Ok(Some(value)) => Some(value),
            _ => None,
        }
    };
}
