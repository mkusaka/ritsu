// A consumer disarms exactly one local ticket or observer. The
// enclosing lock or exclusive borrow identifies the current owner.
use vstd::prelude::*;
#[path = "../../src/waiter.rs"]
mod waiter;
pub(super) use waiter::claim;
