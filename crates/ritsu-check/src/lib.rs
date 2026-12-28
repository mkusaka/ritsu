//! One sequential specification, every concurrency check.
//!
//! See `docs/checking.md` for the design. This crate is for development only.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod checker;
mod derive;
mod engine;
mod held;
mod history;
pub mod hostile;
mod program;
mod rng;
mod sequence;
pub mod sim;
mod spec;
mod stall;
mod subject;

pub use checker::{check, Violation, SEARCH_LIMIT};
pub use derive::Effort;
#[doc(hidden)]
pub use derive::{loom, sequences, shuttle, simulate, threads, Site};
pub use held::Held;
pub use history::{End, History, Interval, OpId, Poll, Record};
pub use rng::Rng;
pub use spec::{Change, Dropped, Kept, Line, Rule, Spec};
pub use subject::{Call, Generate, Ledger, Payload, Subject, CLIENTS};

#[doc = include_str!("misuse.md")]
mod misuse {}
