//! Post-upgrade WebSocket echo for the paired Linux screen. The peer times it.
use futures_util::{SinkExt, StreamExt};
use std::{io, net::TcpListener};
use tokio_tungstenite::{
    tungstenite::{protocol::Role, Message},
    WebSocketStream,
};

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let arm = args.next().expect("ws_screen ritsu|tokio [--once]");
    let once = match args.next().as_deref() {
        None => false,
        Some("--once") => true,
        Some(arg) => panic!("unknown argument {arg}"),
    };
    // The screen gives the server one CPU, and the counts leave it two workers.
    let workers = std::thread::available_parallelism()?.get().min(2);
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    match arm.as_str() {
        "ritsu" => {
            let rt = ritsu::Runtime::builder()
                .workers(workers)
                .capacity(64)
                .build()?;
            println!("{port}");
            for incoming in listener.incoming() {
                let socket = incoming?;
                socket.set_nodelay(true)?;
                socket.set_nonblocking(true)?;
                let task = rt
                    .spawn(async move {
                        let stream = ritsu::io::TcpStream::from_std(socket).unwrap();
                        let mut ws = ritsu_ws::WebSocket::new(
                            stream,
                            ritsu_ws::frame::Role::Server,
                            Default::default(),
                            Vec::new(),
                        )
                        .unwrap();
                        while let Ok(Some(message)) = ws.recv().await {
                            if ws.send(&message).await.is_err() {
                                break;
                            }
                        }
                    })
                    .unwrap();
                if once {
                    rt.block_on(task).unwrap();
                    break;
                }
                task.detach();
            }
        }
        "tokio" => {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(workers)
                .enable_all()
                .build()?;
            println!("{port}");
            for incoming in listener.incoming() {
                let socket = incoming?;
                socket.set_nodelay(true)?;
                socket.set_nonblocking(true)?;
                let task = rt.spawn(async move {
                    let stream = tokio::net::TcpStream::from_std(socket).unwrap();
                    let mut ws = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
                    while let Some(Ok(message @ (Message::Binary(_) | Message::Text(_)))) =
                        ws.next().await
                    {
                        if ws.send(message).await.is_err() {
                            break;
                        }
                    }
                });
                if once {
                    rt.block_on(task).unwrap();
                    break;
                }
            }
        }
        _ => panic!("unknown arm {arm}"),
    }
    Ok(())
}
