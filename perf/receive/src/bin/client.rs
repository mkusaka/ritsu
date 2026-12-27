//! Downloads bytes and throws them away.
//!
//!     client VARIANT PROTOCOL SETTINGS PORT CERTIFICATE CONNECTIONS BYTES
//!
//! Prints the seconds of all transfers together, without opening connections.
use receive::{
    client::{Runtime, Target},
    Protocol, Result, Settings,
};
use std::time::Instant;

fn main() -> Result<()> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let [variant, protocol, settings, port, certificate, connections, bytes] = &arguments[..]
    else {
        panic!("expected seven arguments");
    };
    let protocol = Protocol::parse(protocol);
    let target = Target::new(
        port.parse()?,
        protocol,
        Settings::parse(settings),
        certificate.as_ref(),
    )?;
    let (connections, bytes): (usize, u64) = (connections.parse()?, bytes.parse()?);
    let runtime = Runtime::new(variant, 2)?;
    let times = runtime.each(connections, |connect| {
        let target = target.clone();
        async move {
            let mut sender = connect.open(&target).await?;
            // Buffers and windows of the kernel grow at first.
            sender.download(4 << 20).await?;
            let start = Instant::now();
            sender.download(bytes / connections as u64).await?;
            Ok((start, Instant::now()))
        }
    });
    let start = times.iter().map(|(start, _)| *start).min().unwrap();
    let end = times.iter().map(|(_, end)| *end).max().unwrap();
    println!("{}", (end - start).as_secs_f64());
    Ok(())
}
