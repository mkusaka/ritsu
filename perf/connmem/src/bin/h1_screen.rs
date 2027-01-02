//! HTTP/1.1 server fixture. The counting and timing peers are separate processes.
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper_util::rt::TokioIo;
use ritsu_http::{proto::Status, Error, Exchange, Response, ServerConnection};
use std::{io, net::TcpListener};

const UPLOAD: [u8; 1024] = [b'u'; 1024];
const DOWNLOAD: [u8; 1024] = [b'd'; 1024];
const TEXT: &str = "Hello from Ritsu\n";

async fn answer(mut exchange: Exchange<ritsu::io::TcpStream>) -> Result<(), Error> {
    let response = match exchange.request().target.as_str() {
        "/" => Response::new(Status::OK),
        "/in" => {
            let mut seen = 0;
            let mut data = [0; 1024];
            loop {
                let n = exchange.read(&mut data).await?;
                if n == 0 {
                    break;
                }
                assert_eq!(data[..n], UPLOAD[seen..seen + n]);
                seen += n;
            }
            assert_eq!(seen, UPLOAD.len());
            Response::new(Status::OK)
        }
        "/out" => Response::new(Status::OK).body(DOWNLOAD.to_vec()),
        "/text" => Response::text(Status::OK, TEXT),
        target => panic!("unexpected target {target}"),
    };
    exchange.respond(response).await
}

async fn native(socket: std::net::TcpStream) {
    let stream = ritsu::io::TcpStream::from_std(socket).unwrap();
    ServerConnection::new(stream, Default::default())
        .run(&answer)
        .await
        .unwrap();
}

async fn reference(socket: std::net::TcpStream) {
    let stream = TokioIo::new(tokio::net::TcpStream::from_std(socket).unwrap());
    let service = hyper::service::service_fn(
        |mut request: hyper::Request<hyper::body::Incoming>| async move {
            let reply = match request.uri().path() {
                "/" => Bytes::new(),
                "/in" => {
                    let mut seen = 0;
                    while let Some(frame) = request.body_mut().frame().await {
                        let data = frame?.into_data().expect("unexpected trailers");
                        assert_eq!(data[..], UPLOAD[seen..seen + data.len()]);
                        seen += data.len();
                    }
                    assert_eq!(seen, UPLOAD.len());
                    Bytes::new()
                }
                "/out" => Bytes::from_static(&DOWNLOAD),
                "/text" => Bytes::from_static(TEXT.as_bytes()),
                target => panic!("unexpected target {target}"),
            };
            let mut reply = hyper::Response::new(Full::new(reply));
            if request.uri().path() == "/text" {
                reply.headers_mut().insert(
                    hyper::header::CONTENT_TYPE,
                    hyper::header::HeaderValue::from_static("text/plain; charset=utf-8"),
                );
            }
            Ok::<_, hyper::Error>(reply)
        },
    );
    hyper::server::conn::http1::Builder::new()
        .serve_connection(stream, service)
        .await
        .unwrap();
}

fn accept(socket: io::Result<std::net::TcpStream>) -> io::Result<std::net::TcpStream> {
    let socket = socket?;
    socket.set_nodelay(true)?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let runtime = args.next().expect("h1_screen ritsu|serve|tokio [--once]");
    let once = args.next().is_some_and(|arg| {
        assert_eq!(arg, "--once");
        true
    });
    assert!(args.next().is_none());
    // The screen gives the server one CPU, and the counts leave it two workers.
    let workers = std::thread::available_parallelism()?.get().min(2);
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    match runtime.as_str() {
        "ritsu" => {
            let rt = ritsu::Runtime::builder()
                .workers(workers)
                .capacity(64)
                .build()?;
            println!("listen,{},{}", std::process::id(), port);
            for incoming in listener.incoming() {
                let task = rt.spawn(native(accept(incoming)?)).unwrap();
                if once {
                    rt.block_on(task).unwrap();
                    break;
                }
                task.detach();
            }
        }
        // The listener with its admission and its supervision of handlers, as programs use it.
        "serve" => {
            assert!(!once, "the listener has no single-connection mode");
            let rt = ritsu::Runtime::builder()
                .workers(workers)
                .capacity(64)
                .build()?;
            let address = listener.local_addr()?;
            drop(listener);
            let listener = ritsu::io::TcpListener::bind(address)?;
            println!("listen,{},{}", std::process::id(), port);
            rt.block_on(ritsu_http::serve(
                listener,
                rt.spawner(),
                Default::default(),
                ritsu::sync::CancellationToken::new(),
                answer,
            ))?;
        }
        "tokio" => {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(workers)
                .enable_all()
                .build()?;
            println!("listen,{},{}", std::process::id(), port);
            for incoming in listener.incoming() {
                let task = rt.spawn(reference(accept(incoming)?));
                if once {
                    rt.block_on(task).unwrap();
                    break;
                }
            }
        }
        _ => panic!("unknown runtime {runtime}"),
    }
    Ok(())
}
