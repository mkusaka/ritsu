//! All that this crate takes from `ritsu`, and the only place that names it. When this core
//! becomes a module of `ritsu`, these paths change and nothing else.
pub(crate) use ritsu::{
    coop::checkpoint,
    internal::{
        children::{Completion, Member},
        panicked,
    },
};
/// Names in the interface of this crate.
pub use ritsu::{
    internal::children::{Key, ReadySet},
    JoinError as Panic,
};
