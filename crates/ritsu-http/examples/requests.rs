//! Experimental server: `--features unstable-h2 --example requests [-- http1|h2c [port]]`.
use ritsu::{
    io::{TcpListener, TcpStream},
    sync::CancellationToken,
    Runtime,
};
use ritsu_http::{
    proto::Status,
    requests::{serve_requests, Protocol, RequestExchange},
    Error, Response, ServeConfig,
};

async fn echo(mut x: RequestExchange<TcpStream>) -> Result<(), Error> {
    if x.request().path() != "/echo" {
        return x.respond(Response::new(Status::NOT_FOUND)).await;
    }
    let body = x.read_to_end(8192).await?;
    x.respond(Response::new(Status::OK).body(body)).await
}

fn main() -> std::io::Result<()> {
    let protocol = match std::env::args().nth(1).as_deref() {
        None | Some("http1") => Protocol::Http11,
        Some("h2c") => Protocol::H2,
        _ => return Err(std::io::ErrorKind::InvalidInput.into()),
    };
    let runtime = Runtime::new(2, 1024)?;
    let port = std::env::args()
        .nth(2)
        .map_or(Ok(8080), |s| s.parse())
        .map_err(|_| std::io::Error::other("expected a port from 0 to 65535"))?;
    let listener = TcpListener::bind(([127, 0, 0, 1], port).into())?;
    println!("Listening on http://{}", listener.local_addr()?);
    runtime.block_on(serve_requests(
        listener,
        runtime.spawner(),
        ServeConfig::default(),
        CancellationToken::new(),
        move |io| async move { Ok((io, protocol)) },
        echo,
    ))?;
    Ok(())
}
