//! Echo client for the fuzzing server of the Autobahn test suite. It runs every
//! case the server offers. See `scripts/autobahn.sh`.
use ritsu::{io::TcpStream, time::timeout, LocalExecutor};
use ritsu_ws::{connect, handshake::ClientRequest, Config, Error, Message, WebSocket};
use std::{net::SocketAddr, time::Duration};

const AGENT: &str = "ritsu-ws";

async fn open(address: SocketAddr, target: String) -> Result<WebSocket<TcpStream>, Error> {
    let stream = TcpStream::connect(address).await?;
    stream.set_nodelay(true)?;
    let request = ClientRequest::new(address.to_string(), target);
    connect(stream, &request, Config::default()).await
}

/// Many cases end in a deliberate violation, so an error is a normal outcome.
/// The server judges the behavior.
async fn echo(address: SocketAddr, case: usize) -> Result<(), Error> {
    let mut socket = open(address, format!("/runCase?case={case}&agent={AGENT}")).await?;
    while let Some(message) = socket.recv().await? {
        match socket.send(&message).await {
            Ok(()) | Err(Error::Closed) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

async fn run(address: SocketAddr) -> Result<(), Box<dyn std::error::Error>> {
    let mut socket = open(address, "/getCaseCount".into()).await?;
    let Some(Message::Text(count)) = socket.recv().await? else {
        return Err("no case count".into());
    };
    socket.close(None).await?;
    let count: usize = count.trim().parse()?;
    for case in 1..=count {
        match timeout(Duration::from_secs(120), echo(address, case)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => println!("case {case} of {count}: {error}"),
            Err(_) => println!("case {case} of {count}: no end after two minutes"),
        }
    }
    let mut socket = open(address, format!("/updateReports?agent={AGENT}")).await?;
    socket.close(None).await?;
    println!("Ran {count} cases");
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let address = std::env::args().nth(1).unwrap_or("127.0.0.1:9002".into());
    LocalExecutor::new().run_until(run(address.parse()?))
}
