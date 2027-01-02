// Included only in the pilot's heap binary, with the pinned allocation meter.
#[path = "memory_support/mod.rs"]
mod memory;
use memory::heap::{self, Allocator, Scope};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Write},
};

#[global_allocator]
static ALLOC: Allocator = Allocator;

pub fn start() {
    let scope = Scope::process(8192);
    std::thread::spawn(move || {
        // The census and its output are not part of the server plateau.
        heap::owner("peer");
        for line in io::stdin().lock().lines() {
            let Ok(label) = line else { break };
            let (counts, blocks) = scope.census();
            let mut sizes = BTreeMap::new();
            for (_, bytes) in blocks {
                *sizes.entry(bytes).or_insert(0) += 1;
            }
            println!("{label} {} {} {sizes:?}", counts.live, counts.blocks);
            io::stdout().flush().unwrap();
            if label == "held" {
                let (sites, truncated) = scope.sites();
                eprintln!(
                    "Captured allocation sites: {}; truncated: {truncated}",
                    sites.len()
                );
                for size in [256, 480, 4096, 6560, 12000, 16384, 18432] {
                    if let Some(stack) = sites
                        .iter()
                        .find(|s| s.bytes == size)
                        .and_then(|s| s.stack())
                    {
                        eprintln!("{size} requested bytes: {stack}");
                    }
                }
            }
        }
    });
}
