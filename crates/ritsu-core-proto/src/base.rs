//! All that this crate takes from `ritsu`, and the only place that names it. When this core
//! becomes a module of `ritsu`, these paths change and nothing else.
pub(crate) use ritsu::internal::panicked;
/// Names in the interface of this crate.
pub use ritsu::JoinError as Panic;
