#![feature(proc_macro_hygiene)]
#![allow(dead_code)]
use vstd::prelude::*;
use std::{collections::VecDeque, future::Future};
#[path = "../../ritsu/src/core/group/ordered.rs"]
mod ordered;
fn main() {}

verus! {
// Neither checkpoint nor the drop guards own the deque. Check normal returns
// for arbitrary futures and outputs, not the effects of unregister on drop.
trait Unregister {}
async fn checkpoint() {}

async fn append_and_drain<H: Future + Unpin + Unregister>(mut q: VecDeque<H>, h: H) {
    let ghost prefix = q@;
    ordered::add(&mut q, h);
    let first = ordered::join_next(&mut q).await;
    assert(first.is_some());
    assert(q@ =~= prefix.push(h).drop_first());
    let rest = ordered::join_all(&mut q).await;
    assert(rest@.len() == prefix.len() && q@.len() == 0);
    let again = ordered::join_next(&mut q).await;
    assert(again.is_none());
}
}
