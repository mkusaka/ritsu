//! Skip batch extraction only when neither storage location has waiters.
#[cfg(verus_only)]
use super::members;
use super::{Head, Tail};
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

#[inline]
#[cfg_attr(verus_only, verus_spec(skip =>
    requires btree_map_wf(tail),
    ensures skip <==> members(*head,tail@).is_empty(),
))]
pub(super) fn empty_event<W>(head: &Head<W>, tail: &Tail<W>) -> bool {
    head.is_none() && tail.is_empty()
}
