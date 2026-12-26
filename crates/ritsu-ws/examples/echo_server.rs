//! Echo every message. Run with an optional address, then start the client:
//!
//! ```text
//! cargo run -p ritsu-ws --example echo_server -- 127.0.0.1:9001
//! cargo run -p ritsu-ws --example client -- 127.0.0.1:9001 hello
//! ```
use ritsu::{
    io::{timeout, Listener, Stream},
    LocalExecutor,
};
use ritsu_ws::{
    accept,
    handshake::{OriginPolicy, ServerOptions},
    Config, Error,
};
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};

async fn serve(stream: Stream) -> Result<(), Error> {
    stream.set_nodelay(true)?;
    let options = ServerOptions {
        // An echo has nothing to protect. Keep the default for real services.
        origin: OriginPolicy::Any,
        ..Default::default()
    };
    let config = Config {
        ping_interval: Some(Duration::from_secs(20)),
        idle_timeout: Some(Duration::from_secs(60)),
        ..Default::default()
    };
    let opening = accept(stream, &options, config);
    let Ok(socket) = timeout(Duration::from_secs(10), opening).await else {
        return Ok(());
    };
    let mut socket = socket?;
    let result = loop {
        match socket.recv().await {
            Ok(Some(message)) => match socket.send(&message).await {
                // The peer started to close. Receive its close frame.
                Ok(()) | Err(Error::Closed) => {}
                Err(error) => break Err(error),
            },
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        }
    };
    // Let the peer read a final close frame before the socket disappears.
    let end = Instant::now() + Duration::from_secs(1);
    let _ = socket.into_inner().close_gracefully(1 << 20, end).await;
    result
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let address: SocketAddr = match std::env::args().nth(1) {
        Some(text) => text.parse()?,
        None => ([127, 0, 0, 1], 9001).into(),
    };
    let listener = Listener::bind(address)?;
    println!("Listening on ws://{}", listener.local_addr()?);
    let executor = LocalExecutor::new();
    executor.run_until(async {
        loop {
            let (stream, peer) = listener.accept().await?;
            executor
                .spawn_local(async move {
                    if let Err(error) = serve(stream).await {
                        eprintln!("{peer}: {error}");
                    }
                })
                .detach();
        }
    })
}
