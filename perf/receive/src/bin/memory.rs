//! Heap of a client in three states, in bytes for each connection.
//!
//!     memory VARIANT PROTOCOL PORT CERTIFICATE [SETTINGS]
use receive::{
    client::{Runtime, Target},
    Protocol, Result, Settings,
};
use stats_alloc::{StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{alloc::System, time::Duration};

#[global_allocator]
static HEAP: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn live() -> isize {
    let stats = HEAP.stats();
    stats.bytes_allocated as isize - stats.bytes_deallocated as isize
}

/// The heap once it has stopped to change.
fn settled() -> isize {
    let mut last = live();
    let mut same = 0;
    while same < 10 {
        std::thread::sleep(Duration::from_millis(20));
        let now = live();
        same = if now == last { same + 1 } else { 0 };
        last = now;
    }
    last
}

fn main() -> Result<()> {
    const CONNECTIONS: usize = 20;
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let [variant, protocol, port, certificate, settings @ ..] = &arguments[..] else {
        panic!("expected four arguments");
    };
    let settings = settings.first().map_or("default", |text| text);
    let protocol = Protocol::parse(protocol);
    let target = Target::new(
        port.parse()?,
        protocol,
        Settings::parse(settings),
        certificate.as_ref(),
    )?;
    let runtime = Runtime::new(variant, 2)?;
    let open = || {
        let target = target.clone();
        runtime.each(CONNECTIONS, |connect| {
            let target = target.clone();
            async move {
                let mut sender = connect.open(&target).await?;
                sender.download(4 << 20).await?;
                Ok(sender)
            }
        })
    };
    // Whatever stays for the whole program is there after the first round.
    drop(open());
    let before = settled();
    let per_connection = |now: isize| (now - before) / CONNECTIONS as isize;
    let senders = open();
    println!("idle,{}", per_connection(settled()));

    // The consumer takes the head of a response and nothing of its body.
    let mut senders = senders.into_iter();
    let stalled = runtime.each(CONNECTIONS, |_| {
        let mut sender = senders.next().unwrap();
        async move {
            let response = sender.get(1 << 30).await?;
            Ok((sender, response))
        }
    });
    println!("stalled,{}", per_connection(settled()));
    drop(stalled);
    println!("cancelled,{}", per_connection(settled()));
    Ok(())
}
