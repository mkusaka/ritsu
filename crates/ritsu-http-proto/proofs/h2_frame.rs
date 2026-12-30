#![feature(proc_macro_hygiene, allocator_ext)]
use vstd::prelude::*;
include!("support/h2_frame.rs");
fn main() {}

verus! {
// Standard library boundary: see docs/tcb.md. No capacity postcondition.
pub assume_specification<T, A: std::alloc::Allocator>[Vec::<T, A>::reserve_exact]
    (v: &mut Vec<T, A>, additional: usize)
    requires std::mem::size_of::<T>() == 1, old(v).len() + additional <= isize::MAX,
    ensures final(v)@ == old(v)@;
}
