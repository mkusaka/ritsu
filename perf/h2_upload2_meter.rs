//! Diagnostic-only scopebudget overlay. Neither the server library nor timings use it.
#[path = "scopebudget/mod.rs"]
mod scopebudget;
use scopebudget::heap::{self, Allocator, Heap};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Write},
};

#[global_allocator]
static ALLOC: Allocator = Allocator;

pub fn start() {
    // The overlay interprets this limit as keeping stacks for live blocks only.
    let heap = Heap::process(usize::MAX);
    std::thread::spawn(move || {
        heap::owner("peer");
        for input in io::stdin().lock().lines() {
            let label = input.unwrap();
            let (counts, blocks) = heap.live_sites();
            let mut sites = BTreeMap::new();
            let mut missing = 0;
            for (requested, usable, site) in blocks {
                let stack = site.as_ref().and_then(|site| site.stack());
                let stack = if let Some(stack) =
                    stack.filter(|s| s.status() == std::backtrace::BacktraceStatus::Captured)
                {
                    stack.to_string().replace('\n', "\\n").replace('\t', "\\t")
                } else {
                    missing += 1;
                    String::new()
                };
                *sites.entry((requested, usable, stack)).or_insert(0) += 1;
            }
            let mut out = io::stdout().lock();
            writeln!(
                out,
                "{label}\t{}\t{}\t{}\t{missing}",
                counts.live,
                counts.blocks,
                sites.len()
            )
            .unwrap();
            for ((requested, usable, stack), blocks) in sites {
                writeln!(out, "{requested}\t{usable}\t{blocks}\t{stack}").unwrap();
            }
            out.flush().unwrap();
        }
    });
}
