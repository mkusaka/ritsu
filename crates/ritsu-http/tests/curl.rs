//! Interoperation with curl. Skipped if it is not installed.
mod common;
use common::within;
use ritsu::{
    io::{TcpListener, TcpStream},
    sync::CancellationToken,
    Runtime,
};
use ritsu_http::{
    proto::{Headers, Status},
    serve, Error, Exchange, Response, ServeConfig,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

/// Report the request in a header and return its body as a stream.
async fn echo(mut exchange: Exchange<TcpStream>) -> Result<(), Error> {
    if exchange.request().path() == "/fixed" {
        return exchange.respond(Response::text(Status::OK, "fixed")).await;
    }
    let body = exchange.read_to_end(1 << 20).await?;
    let mut headers = Headers::new();
    let chunked = exchange.request().headers.contains("transfer-encoding");
    headers.append("X-Chunked", chunked.to_string())?;
    exchange.start(Status::OK, headers, None).await?;
    exchange.write(&body).await
}

fn curl(args: &[&str], input: &[u8]) -> String {
    let mut child = Command::new("curl")
        // Ignore the user's configuration and any proxy.
        .args(["-q", "--noproxy", "*", "-sS", "--max-time", "25"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{args:?} {}", output.status);
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn curl_understands_every_response_form() {
    let version = Command::new("curl").arg("--version").output();
    if !version.is_ok_and(|output| output.status.success()) {
        eprintln!("curl is not available, skipping");
        return;
    }
    let runtime = Runtime::new(2, 32).unwrap();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (fixed, stream) = (format!("{base}/fixed"), format!("{base}/stream"));
    let stop = CancellationToken::new();
    let config = ServeConfig::default();
    let mut server = runtime.join_set();
    let serving = serve(listener, runtime.spawner(), config, stop.clone(), echo);
    server.spawn(serving).ok().unwrap();

    // The second transfer reports zero new connections.
    let twice = curl(&["-w", "[%{num_connects}]", &fixed, &fixed], b"");
    assert_eq!(twice, "fixed[1]fixed[0]");
    let head = curl(&["-I", &fixed], b"");
    assert!(head.contains("Content-Length: 5\r\n") && !head.contains("fixed"));
    assert_eq!(curl(&["-0", &fixed], b""), "fixed");

    let body = "0123456789abcdef".repeat(8 * 1024);
    let post = ["--data-binary", "@-", "-D", "-"];
    let run = |extra: &[&str]| {
        let args = [&post[..], extra, &[&*stream]].concat();
        let text = curl(&args, body.as_bytes());
        let (head, received) = text.rsplit_once("\r\n\r\n").unwrap();
        assert!(received == body, "{extra:?}");
        head.to_owned()
    };
    assert!(run(&["-H", "Expect:"]).contains("X-Chunked: false"));
    assert!(run(&["-H", "Transfer-Encoding: chunked"]).contains("X-Chunked: true"));
    assert!(run(&["-H", "Expect: 100-continue"]).starts_with("HTTP/1.1 100 Continue\r\n"));
    // The end of an HTTP/1.0 stream is the end of the connection.
    let old = run(&["-0"]);
    assert!(old.contains("Connection: close") && !old.contains("Transfer-Encoding"));

    stop.cancel();
    let (_, report) = within(server.join_next()).unwrap();
    let report = report.unwrap().unwrap();
    assert_eq!((report.failed, report.aborted), (0, 0));
}
