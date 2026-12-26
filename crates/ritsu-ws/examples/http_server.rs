//! A WebSocket endpoint inside an HTTP server. Open the printed address in a
//! browser. Usage: http_server [port]
use ritsu::{
    future::race,
    io::{Listener, Stream},
    sync::CancellationToken,
    LocalExecutor, Runtime,
};
use ritsu_http::{
    proto::{Headers, Method, Status},
    serve, Error, Exchange, Response, ServeConfig,
};
use ritsu_ws::{
    frame::Role,
    handshake::{ServerOptions, UpgradeRequest},
    CloseCode, CloseFrame, Config, Message, WebSocket,
};

const PAGE: &str = r#"<!doctype html>
<title>Ritsu echo</title>
<form><input autofocus><button>Send</button></form><pre></pre>
<script>
const log = text => document.querySelector("pre").append(text + "\n");
const socket = new WebSocket("/echo");
socket.onopen = () => log("connected");
socket.onmessage = event => log(event.data);
socket.onclose = event => log("closed with " + event.code);
document.querySelector("form").onsubmit = event => {
  event.preventDefault();
  socket.send(document.querySelector("input").value);
};
</script>
"#;

async fn handle(mut exchange: Exchange<Stream>) -> Result<(), Error> {
    let request = exchange.request();
    let response = match (&request.method, request.path()) {
        (_, "/echo") => return echo(exchange).await,
        (Method::Get | Method::Head, "/") => Response::new(Status::OK)
            .header("Content-Type", "text/html; charset=utf-8")?
            .body(PAGE),
        _ => Response::text(Status::NOT_FOUND, "Not found\n"),
    };
    exchange.respond(response).await
}

async fn echo(mut exchange: Exchange<Stream>) -> Result<(), Error> {
    let options = ServerOptions {
        // The names of this server. Without them a hostile page could connect
        // through a name of its own that resolves to this address.
        hosts: vec!["localhost".into(), "127.0.0.1".into()],
        ..Default::default()
    };
    let request = exchange.request();
    let answer = options.respond(&UpgradeRequest::new(
        request.method.as_str(),
        &request.target,
        request.headers.iter(),
    ));
    let upgrade = match answer {
        Ok(upgrade) => upgrade,
        Err(rejection) => {
            let status = Status::new(rejection.status()).unwrap_or(Status::BAD_REQUEST);
            let mut response = Response::text(status, format!("{rejection}\n"));
            for (name, value) in rejection.headers() {
                response = response.header(name, value)?;
            }
            return exchange.respond(response).await;
        }
    };
    let shutdown = exchange.shutdown_token();
    let headers = Headers::from_pairs(upgrade.headers())?;
    // Frames may have arrived together with the request.
    let (stream, early) = exchange.upgrade(headers).await?.into_parts();
    let mut socket =
        WebSocket::new(stream, Role::Server, Config::default(), early).map_err(Error::other)?;
    loop {
        // Dropping the receive loses nothing.
        let stop = async {
            shutdown.cancelled().await;
            Ok(None)
        };
        let Some(message) = race(socket.recv(), stop).await.map_err(Error::other)? else {
            break;
        };
        if let Message::Text(text) = &message {
            println!("{text}");
        }
        socket.send(&message).await.map_err(Error::other)?;
    }
    // Has no effect if the client closed first.
    let bye = CloseFrame::from(CloseCode::GOING_AWAY);
    socket.close(bye).await.map_err(Error::other)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = std::env::args()
        .nth(1)
        .as_deref()
        .unwrap_or("8080")
        .parse()?;
    let runtime = Runtime::new(4, 1024)?;
    let listener = Listener::bind(([127, 0, 0, 1], port).into())?;
    println!("Listening on http://{}", listener.local_addr()?);
    let serving = serve(
        listener,
        runtime.spawner(),
        ServeConfig::default(),
        // Cancel this token to stop gracefully.
        CancellationToken::new(),
        handle,
    );
    LocalExecutor::new().run_until(serving)?;
    Ok(())
}
