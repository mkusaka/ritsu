//! Leaving HTTP on both sides, over scripted streams and sockets.
mod common;
use common::{within, Script, Step};
use ritsu::{
    io::{AsyncRead, AsyncWrite, TcpListener, TcpStream, Transfer},
    sync::CancellationToken,
    Runtime,
};
use ritsu_http::{
    proto::{Headers, Method, Status},
    serve, ClientConnection, ConnectionConfig, Error, Exchange, Response, ServeConfig,
    ServerConfig, ServerConnection, Upgrade,
};

const OFFER: &str = "GET /chat HTTP/1.1\r\nHost: a\r\nConnection: keep-alive, Upgrade\r\nUpgrade: other, Echo\r\n\r\n";

/// The shape of a handshake that knows nothing about this crate.
fn handshake(
    method: &str,
    target: &str,
    headers: &[(&str, &[u8])],
) -> Result<Vec<(String, String)>, &'static str> {
    if method != "GET" || target != "/chat" {
        return Err("wrong request");
    }
    let offer = headers.iter().find(|(name, _)| *name == "Upgrade");
    offer.ok_or("no offer")?;
    Ok([
        ("Connection", "Upgrade"),
        ("Upgrade", "echo"),
        ("X-Accept", "1"),
    ]
    .map(|(n, v)| (n.to_owned(), v.to_owned()))
    .into())
}

/// Return every byte until the client stops sending.
async fn echo<S: AsyncRead + AsyncWrite>(exchange: Exchange<S>) -> Result<(), Error> {
    let request = exchange.request();
    let list: Vec<_> = request.headers.iter().collect();
    let answer =
        handshake(request.method.as_str(), &request.target, &list).map_err(Error::other)?;
    let mut stream = exchange.upgrade(Headers::from_pairs(answer)?).await?;
    let mut piece = [0; 3];
    loop {
        match stream.read(&mut piece).await? {
            0 => return Ok(()),
            n => Transfer::new(&piece[..n]).write_all(&mut stream).await?,
        }
    }
}

const ACCEPTED: &str =
    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: echo\r\nX-Accept: 1\r\nConnection: Upgrade\r\n\r\n";

#[test]
fn a_handler_takes_the_stream_with_early_bytes() {
    let input = format!("{OFFER}early bytes GET / HTTP/1.1\r\n\r\n");
    for at in 1..input.len() {
        let (a, b) = input.split_at(at);
        let (script, output) = Script::new([Step::Data(a.into()), Step::Data(b.into())]);
        let connection = ServerConnection::new(script, ServerConfig::default());
        within(connection.run(&echo)).unwrap();
        let rest = &input[OFFER.len()..];
        assert_eq!(output.text(), format!("{ACCEPTED}{rest}"), "{at}");
    }
}

#[test]
fn an_impossible_upgrade_is_an_ordinary_error_response() {
    let plain = OFFER.replace("keep-alive, Upgrade", "keep-alive");
    let old = OFFER.replace("HTTP/1.1", "HTTP/1.0");
    let foreign = OFFER.replace(", Echo", "");
    let body = OFFER.replace("Host", "Content-Length: 1\r\nHost") + "x";
    for input in [plain, old, foreign, body] {
        let (script, output) = Script::text(&input);
        let connection = ServerConnection::new(script, ServerConfig::default());
        assert!(within(connection.run(&echo)).is_err());
        assert!(output.text().starts_with("HTTP/1.1 400 "), "{input}");
    }
    // Without an attempt to upgrade, the offer has no effect.
    let (script, output) = Script::text(&OFFER.repeat(2));
    let connection = ServerConnection::new(script, ServerConfig::default());
    let ignore = |mut exchange: Exchange<Script>| async move {
        exchange.respond(Response::new(Status::OK)).await
    };
    within(connection.run(&ignore)).unwrap();
    assert_eq!(output.text().matches("HTTP/1.1 200 OK").count(), 2);
}

fn client(text: &str) -> (ClientConnection<Script>, common::Output) {
    let (script, output) = Script::text(text);
    (
        ClientConnection::new(script, ConnectionConfig::default()),
        output,
    )
}

fn offer() -> Headers {
    Headers::from_pairs([("Host", "a"), ("Upgrade", "echo")]).unwrap()
}

#[test]
fn a_client_accepts_only_an_offered_protocol() {
    within(async {
        let (c, output) = client(&format!("HTTP/1.1 103 \r\n\r\n{ACCEPTED}first"));
        let Upgrade::Accepted(head, stream) = c.upgrade("/chat", &offer()).await.unwrap() else {
            panic!("refused");
        };
        assert_eq!(head.headers.get_str("x-accept"), Some("1"));
        assert_eq!(stream.into_parts().1, b"first");
        assert_eq!(
            output.text(),
            "GET /chat HTTP/1.1\r\nHost: a\r\nUpgrade: echo\r\nConnection: Upgrade\r\n\r\n"
        );
        for reply in [
            ACCEPTED.replace(": echo", ": other"),
            ACCEPTED.replace("Upgrade: echo\r\n", ""),
            ACCEPTED.replace("Connection: Upgrade\r\n", ""),
        ] {
            let result = client(&reply).0.upgrade("/chat", &offer()).await;
            assert!(matches!(result, Err(Error::UnexpectedInterim)));
        }
        // An ordinary answer leaves an ordinary connection.
        let reply = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nno";
        let Upgrade::Refused(head, mut c) =
            client(reply).0.upgrade("/chat", &offer()).await.unwrap()
        else {
            panic!("accepted");
        };
        assert_eq!(head.status, Status::OK);
        assert_eq!(c.read_to_end(9).await.unwrap(), b"no");
        assert!(c.is_reusable());
        let missing = Headers::from_pairs([("Host", "a")]).unwrap();
        assert!(client("").0.upgrade("/", &missing).await.is_err());
        // Upgrade stays reserved in ordinary requests.
        let sent = client(reply).0.send(&Method::Get, "/", &offer(), b"").await;
        assert!(matches!(sent, Err(Error::Header(_))));
    });
}

#[test]
fn connect_opens_a_tunnel_or_returns_the_refusal() {
    within(async {
        let none = Headers::new();
        // Length fields of a successful answer have no meaning.
        let (c, output) = client("HTTP/1.1 200 \r\nContent-Length: 9\r\n\r\nhi");
        let Upgrade::Accepted(_, mut stream) = c.connect("b:443", &none).await.unwrap() else {
            panic!("refused");
        };
        let mut piece = [0; 1];
        assert_eq!(stream.read(&mut piece).await.unwrap(), 1);
        assert_eq!(stream.write(b"!").await.unwrap(), 1);
        assert_eq!(stream.into_parts().1, b"i");
        assert_eq!(
            output.text(),
            "CONNECT b:443 HTTP/1.1\r\nHost: b:443\r\n\r\n!"
        );
        let reply = "HTTP/1.1 407 \r\nContent-Length: 2\r\n\r\nno";
        let Upgrade::Refused(head, mut c) = client(reply).0.connect("b:443", &none).await.unwrap()
        else {
            panic!("accepted");
        };
        assert_eq!(head.status.code(), 407);
        assert_eq!(c.read_to_end(9).await.unwrap(), b"no");
        assert!(client(reply).0.connect("b", &none).await.is_err());
    });
}

#[test]
fn an_early_acceptance_does_not_cut_off_the_request() {
    let slow = |text: &str| {
        let (mut script, output) = Script::text(text);
        script.write_size = 5;
        let config = ConnectionConfig::default();
        (ClientConnection::new(script, config), output)
    };
    within(async {
        let (c, output) = slow(&format!("{ACCEPTED}first"));
        let Upgrade::Accepted(_, stream) = c.upgrade("/chat", &offer()).await.unwrap() else {
            panic!("refused");
        };
        assert_eq!(stream.into_parts().1, b"first");
        assert!(output.text().ends_with("\r\n\r\n"), "{}", output.text());

        let (c, output) = slow("HTTP/1.1 200 \r\n\r\n");
        let tunnel = c.connect("b:443", &Headers::new()).await.unwrap();
        assert!(matches!(tunnel, Upgrade::Accepted(..)));
        assert_eq!(
            output.text(),
            "CONNECT b:443 HTTP/1.1\r\nHost: b:443\r\n\r\n"
        );
    });
}

#[test]
fn accepted_tunnel_flushes_the_request_before_handoff() {
    use std::{future::pending, io};

    struct Buffered {
        reply: Script,
        flushing: bool,
        flushed: bool,
    }
    impl AsyncRead for Buffered {
        async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
            self.reply.read(dst).await
        }
    }
    impl AsyncWrite for Buffered {
        async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
            Ok(src.len())
        }
        async fn flush(&mut self) -> io::Result<()> {
            // The first flush cannot finish before the early response is read.
            if !std::mem::replace(&mut self.flushing, true) {
                pending::<()>().await;
            }
            self.flushed = true;
            Ok(())
        }
    }

    let io = Buffered {
        reply: Script::text("HTTP/1.1 200 \r\n\r\n").0,
        flushing: false,
        flushed: false,
    };
    let c = ClientConnection::new(io, ConnectionConfig::default());
    let Upgrade::Accepted(_, stream) = within(c.connect("b:443", &Headers::new())).unwrap() else {
        panic!("refused");
    };
    assert!(stream.into_parts().0.flushed);
}

#[test]
fn both_sides_switch_over_tcp_and_shutdown_waits_for_the_handler() {
    let runtime = Runtime::new(2, 16).unwrap();
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let stop = CancellationToken::new();
    let mut server = runtime.join_set();
    let config = ServeConfig::default();
    let monitor = config.monitor.clone();
    let serving = serve(listener, runtime.spawner(), config, stop.clone(), echo);
    server.spawn(serving).ok().unwrap();
    within(async {
        let stream = TcpStream::connect(address).await.unwrap();
        let c = ClientConnection::new(stream, ConnectionConfig::default());
        let Upgrade::Accepted(_, mut stream) = c.upgrade("/chat", &offer()).await.unwrap() else {
            panic!("refused");
        };
        // Switch and Drop of scripts/models/Upgrade.tla: the 101 returns no place.
        assert_eq!(monitor.stats().connections, 1);
        stop.cancel();
        for text in [&b"ping"[..], b"pong"] {
            Transfer::new(text).write_all(&mut stream).await.unwrap();
            let mut back = [0; 4];
            Transfer::new(&mut back[..])
                .read_exact(&mut stream)
                .await
                .unwrap();
            assert_eq!(back, text);
        }
        drop(stream);
        let (_, report) = server.join_next().await.unwrap();
        let report = report.unwrap().unwrap();
        assert_eq!((report.failed, report.aborted), (0, 0));
        assert_eq!(monitor.stats().connections, 0);
    });
}
