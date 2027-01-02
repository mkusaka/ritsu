//! Server stream state, driven by validated codec events and monotone milliseconds.
//! A returned error ends the connection. A Reset action ends just its stream.
//! Reserve space for the action before calling; never replay a consumed event.
#[cfg(test)]
mod field_tests;
mod fields;
mod input;
mod limits;
mod rules;
#[cfg(test)]
mod tests;

use super::frame::{Frame, Payload};
use super::hpack;
pub use fields::{Fields, Request};

// Allocate the connection arenas only on the first complete block.
type Decoder = Option<Box<hpack::Decoder>>;

include!("machine.rs");

impl Streams {
    /// Whether a hard decoded field budget made this connection's HPACK
    /// context unusable. A caller must close it, not resume on a sibling.
    pub fn decoded_budget_exhausted(&self) -> bool {
        self.decoder
            .as_deref()
            .is_some_and(hpack::Decoder::exhausted)
    }
}
