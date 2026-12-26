//! Send each argument as a text message and print the answers. See the
//! `echo_server` example.
use ritsu::{
    future::try_join,
    io::{timeout, Stream},
    LocalExecutor,
};
use ritsu_ws::{connect, handshake::ClientRequest, CloseCode, CloseFrame, Config, Message};
use std::{error::Error, net::SocketAddr, time::Duration};

async fn talk(address: SocketAddr, messages: Vec<String>) -> Result<(), Box<dyn Error>> {
    let stream = Stream::connect(address).await?;
    let request = ClientRequest::new(address.to_string(), "/");
    let socket = connect(stream, &request, Config::default()).await?;
    // Send without waiting for the answers.
    let (mut receiver, mut sender) = socket.into_split(Stream::into_split);
    let send = async {
        for text in &messages {
            sender.send(text.as_str()).await?;
        }
        Ok(())
    };
    let receive = async {
        for _ in &messages {
            match receiver.recv().await? {
                Some(Message::Text(answer)) => println!("{answer}"),
                Some(Message::Binary(bytes)) => println!("{} bytes", bytes.len()),
                None => return Err("server closed early".into()),
            }
        }
        Ok::<_, Box<dyn Error>>(())
    };
    try_join(send, receive).await?;
    receiver.close(CloseFrame::from(CloseCode::NORMAL)).await?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let address = args.next().unwrap_or("127.0.0.1:9001".into()).parse()?;
    let messages = args.collect();
    LocalExecutor::new()
        .run_until(timeout(Duration::from_secs(10), talk(address, messages)))
        .map_err(|_| "server took too long")?
}
