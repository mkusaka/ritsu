//! Streams of a caller that report what did not happen, or never finish.
mod common;
use common::{within, Script, Step};
use ritsu::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};
use ritsu_http::{
    proto::{Headers, Method, Status},
    ClientConnection, ConnectionConfig, Error, Phase, Response, ServerConfig, ServerConnection,
};
use std::{future::pending, io, time::Duration};

/// How one call of a stream breaks its contract.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lie {
    WriteZero,
    WriteTooMuch,
    FlushNever,
}

struct Liar(Script, Lie, usize);

impl AsyncRead for Liar {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        self.0.read(dst).await
    }
}

impl AsyncWrite for Liar {
    async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
        self.2 += 1;
        assert!(self.2 < 1000, "the client writes again and again");
        match self.1 {
            Lie::WriteZero => Ok(0),
            Lie::WriteTooMuch => Ok(src.len() + 1),
            _ => self.0.write(src).await,
        }
    }
    async fn flush(&mut self) -> io::Result<()> {
        if self.1 == Lie::FlushNever {
            return pending().await;
        }
        Ok(())
    }
}

/// The error that ends a request.
fn answer(lie: Lie) -> Error {
    let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec();
    // Without a flush the peer has no request, so it sends nothing.
    let step = if lie == Lie::FlushNever {
        Step::Stall
    } else {
        Step::After("/", ok)
    };
    let (script, _) = Script::new([step]);
    within(async {
        let mut config = ConnectionConfig::default();
        config.write_stall_timeout = Duration::from_millis(50);
        // A failed write is reported once the wait for an early response ends.
        config.response_timeout = Duration::from_millis(200);
        let mut client = ClientConnection::new(Liar(script, lie, 0), config);
        let mut host = Headers::new();
        host.append("Host", "a").unwrap();
        let ask = async {
            client.send(&Method::Get, "/", &host, b"").await?;
            client.read_to_end(2).await
        };
        match timeout(Duration::from_secs(5), ask).await {
            Ok(Ok(body)) => panic!("{lie:?} was believed: {body:?}"),
            Ok(Err(error)) => error,
            Err(_) => panic!("{lie:?} hangs"),
        }
    })
}

#[test]
fn a_write_that_reports_nothing_or_too_much_ends_the_client() {
    assert!(matches!(answer(Lie::WriteZero), Error::Io(e) if e.kind() == io::ErrorKind::WriteZero));
    assert!(
        matches!(answer(Lie::WriteTooMuch), Error::Io(e) if e.kind() == io::ErrorKind::InvalidData)
    );
}

#[test]
fn a_flush_that_never_ends_is_cut_off_in_the_client_and_in_the_server() {
    assert!(matches!(
        answer(Lie::FlushNever),
        Error::Timeout(Phase::Write)
    ));
    let (script, _) = Script::text("GET / HTTP/1.1\r\nHost: a\r\n\r\n");
    let mut config = ServerConfig::default();
    config.write_timeout = Duration::from_millis(50);
    let connection = ServerConnection::new(Liar(script, Lie::FlushNever, 0), config);
    within(async {
        let run = connection.run(&|exchange| async move {
            let mut exchange = exchange;
            exchange.respond(Response::new(Status::OK).body("ok")).await
        });
        let ended = timeout(Duration::from_secs(5), run).await;
        let error = ended.expect("the server hangs").unwrap_err();
        assert!(matches!(error, Error::Timeout(Phase::Write)));
    });
}
