//! One sequential specification, every concurrency check.
//!
//! See `docs/checking.md` for the design. This crate is for development only.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod checker;
mod history;
mod rng;
mod spec;

pub use checker::{check, Violation, SEARCH_LIMIT};
pub use history::{End, History, Interval, OpId, Poll, Record};
pub use rng::Rng;
pub use spec::{Dropped, Line, Rule, Spec};
