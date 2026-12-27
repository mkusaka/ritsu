//! What the owner of a local executor does next.
#[cfg(verus_only)]
use vstd::prelude::*;

/// The next action of the owner.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy)]
pub enum Turn {
    Park,
    Root,
    Task,
}

/// Prefer a ready root. Never remove a task before polling the root. The root
/// could return, unwind or call tick itself, and leave the removed task stranded.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        (out == Turn::Task) <==> (!root && nonempty),
        (out == Turn::Root) <==> root,
        (out == Turn::Park) <==> (!root && !nonempty),
))]
pub fn choose(root: bool, nonempty: bool) -> Turn {
    if root {
        Turn::Root
    } else if nonempty {
        Turn::Task
    } else {
        Turn::Park
    }
}
