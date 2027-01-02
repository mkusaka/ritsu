//! The census output contract: retained size histogram and calls by window.
use crate::memory::heap::{Allocator, Scope};
use std::collections::BTreeMap;

pub use crate::memory::heap::owner;
#[global_allocator]
static ALLOC: Allocator = Allocator;

pub fn snapshot(scope: &Scope) -> (usize, usize) {
    let (counts, live) = scope.census();
    let mut hist = BTreeMap::new();
    for block in live {
        *hist.entry(block).or_insert(0usize) += 1;
    }
    println!("{}/{} {hist:?}", counts.live, counts.blocks);
    (counts.calls(), counts.reallocations)
}

pub fn calls(scope: &Scope) -> (usize, usize) {
    let counts = scope.counts();
    (counts.calls(), counts.reallocations)
}

pub fn end(scope: Scope, (calls, grows): (usize, usize), warm: Option<(usize, usize)>) {
    let counts = scope.counts();
    drop(scope);
    if let Some((start, reallocs)) = warm {
        print!(
            "after={} warm calls={} reallocs={} ",
            counts.live,
            counts.calls() - start,
            counts.reallocations - reallocs,
        );
    }
    println!(
        "busy calls={} reallocs={}",
        counts.calls() - calls,
        counts.reallocations - grows
    );
}
