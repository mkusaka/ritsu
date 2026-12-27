//! What one connection does for each GiB of a body, without a measurement of time.
//!
//!     tally VARIANT PROTOCOL PORT CERTIFICATE
use receive::{
    client::{Runtime, Target},
    tally::{Calls, ACCEPTED, DELIVERED, RECEIVED, SENT},
    Protocol, Result, Settings,
};
use stats_alloc::{StatsAlloc, INSTRUMENTED_SYSTEM};
use std::alloc::System;

#[global_allocator]
static HEAP: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn main() -> Result<()> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let [variant, protocol, port, certificate] = &arguments[..] else {
        panic!("expected four arguments");
    };
    let target = Target::new(
        port.parse()?,
        Protocol::parse(protocol),
        Settings::default(),
        certificate.as_ref(),
    )?;
    let runtime = Runtime::new(variant, 2)?;
    let places: [(&str, &'static Calls); 4] = [
        ("received", &RECEIVED),
        ("sent", &SENT),
        ("delivered", &DELIVERED),
        ("accepted", &ACCEPTED),
    ];
    let found = runtime.each(1, |connect| {
        let target = target.clone();
        async move {
            let mut sender = connect.open(&target).await?;
            sender.download(4 << 20).await?;
            for (_, calls) in places {
                calls.take();
            }
            let before = HEAP.stats();
            sender.download(1 << 30).await?;
            Ok((places.map(|(_, calls)| calls.take()), HEAP.stats() - before))
        }
    });
    let (calls, heap) = &found[0];
    for ((name, _), [done, bytes, pending]) in places.iter().zip(calls) {
        println!("{name},{done},{bytes},{pending}");
    }
    let count = heap.allocations + heap.reallocations;
    println!("heap,{count},{},0", heap.bytes_allocated);
    Ok(())
}
