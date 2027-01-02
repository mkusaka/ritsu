//! Server stream state, driven by validated codec events and monotone milliseconds.
//! A returned error ends the connection. A Reset action ends just its stream.
//! Reserve space for the action before calling; never replay a consumed event.
#[cfg(all(test, feature = "alloc"))]
mod field_tests;
#[cfg(feature = "alloc")]
mod fields;
#[cfg(feature = "alloc")]
mod input;
mod limits;
mod rules;
#[cfg(all(test, feature = "alloc"))]
mod tests;

#[cfg(feature = "alloc")]
use super::{
    frame::{Frame, Payload},
    hpack,
};
#[cfg(feature = "alloc")]
use alloc::{boxed::Box, vec::Vec};
#[cfg(feature = "alloc")]
pub use fields::{Fields, Request};
#[cfg(not(feature = "alloc"))]
pub use limits::{Error, Pace};

// Allocate the connection arenas only on the first complete block.
#[cfg(feature = "alloc")]
type Decoder = Option<Box<hpack::Decoder>>;

#[cfg(feature = "alloc")]
include!("machine.rs");

#[cfg(feature = "alloc")]
impl Streams {
    /// Whether a hard decoded field budget made this connection's HPACK
    /// context unusable. A caller must close it, not resume on a sibling.
    pub fn decoded_budget_exhausted(&self) -> bool {
        self.decoder
            .as_deref()
            .is_some_and(hpack::Decoder::exhausted)
    }
}
