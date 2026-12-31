//! Compare what a client sees with the requests in the same bytes. The parser
//! reads them whole, the server in pieces. Shared by a test and /fuzz.
use super::common::{within, Script, Step};
use super::properties::{receive, Delivery, Received};
use ritsu_http::{
    proto::{Framing, Method, RequestHead, RequestParser, Status, Version},
    Error, Exchange, Response, ServerConfig, ServerConnection,
};

/// Longest body that the handler accepts.
const LIMIT: usize = 1024;
const INTERIM: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";

fn echo(head: &RequestHead, body: Vec<u8>) -> Response {
    let line = format!("{} {}", head.method.as_str(), head.target);
    let response = Response::new(Status::OK).header("Request", line);
    response.unwrap().body(body)
}

async fn reply(mut exchange: Exchange<Script>) -> Result<(), Error> {
    let body = exchange.read_to_end(LIMIT).await?;
    let response = echo(exchange.request(), body);
    exchange.respond(response).await
}

/// The answer to one request, and whether another may follow. Nothing if the
/// client left in the middle of the body.
fn answer(
    message: &Received<RequestHead>,
    error: Option<Status>,
) -> Option<(Result<Response, Status>, bool)> {
    let head = &message.head;
    let mut expectations = head.headers.get_all("expect");
    let refused = if head.method == Method::Connect {
        Status::NOT_IMPLEMENTED
    } else if waits(message) && expectations.any(|e| !e.eq_ignore_ascii_case(b"100-continue")) {
        Status::EXPECTATION_FAILED
    } else if message.body.len() > LIMIT
        || matches!(message.framing, Framing::Length(n) if n > LIMIT as u64)
    {
        Status::CONTENT_TOO_LARGE
    } else if message.complete {
        let response = echo(head, message.body.clone());
        return Some((Ok(response), head.wants_keep_alive()));
    } else {
        error?
    };
    Some((Err(refused), false))
}

/// Whether the client may wait for permission to send the body.
fn waits(message: &Received<RequestHead>) -> bool {
    message.head.version == Version::Http11
        && message.head.headers.contains("expect")
        && message.framing != Framing::Length(0)
}

/// Take exactly this response from the front of the output.
fn take(
    out: &mut &[u8],
    response: Result<Response, Status>,
    request: Option<&RequestHead>,
    keep: bool,
) {
    let response = response.unwrap_or_else(|status| Response::text(status, status.reason()));
    let end = out.windows(4).position(|w| w == b"\r\n\r\n");
    let (head, rest) = out.split_at(end.expect("a missing response") + 4);
    let lines = std::str::from_utf8(head).unwrap().split_inclusive("\r\n");
    let (dates, mut lines): (Vec<_>, Vec<_>) = lines.partition(|l| l.starts_with("Date: "));
    assert_eq!(dates.len(), 1);
    let start = format!(
        "HTTP/1.1 {} {}\r\n",
        response.status.code(),
        response.status.reason()
    );
    assert_eq!(lines.remove(0), start);
    let mut expected = vec![format!("Content-Length: {}\r\n", response.body.len())];
    match request.map(|head| head.version) {
        _ if !keep => expected.push("Connection: close\r\n".into()),
        Some(Version::Http10) => expected.push("Connection: keep-alive\r\n".into()),
        _ => (),
    }
    for (name, value) in response.headers.iter() {
        let value = std::str::from_utf8(value).unwrap();
        expected.push(format!("{name}: {value}\r\n"));
    }
    expected.push("\r\n".into());
    lines.sort_unstable();
    expected.sort_unstable();
    assert_eq!(lines, expected);
    let body = match request {
        Some(head) if head.method == Method::Head => &[],
        _ => &response.body[..],
    };
    *out = rest.strip_prefix(body).expect("another body");
}

/// The first byte and the sizes after it split the input as in http_request.
/// They also limit each write. Returns the statuses that the client saw.
pub fn exercise(data: &[u8]) -> Vec<u16> {
    let (delivery, input) = Delivery::from_bytes(data);
    let parsed = receive::<RequestParser>([input], delivery.limits, usize::MAX);
    let mut statuses = Vec::new();
    for split in [false, true] {
        let pieces = if split {
            delivery.pieces(input)
        } else {
            vec![input]
        };
        // An empty read would be the end of the stream.
        let pieces = pieces.into_iter().filter(|piece| !piece.is_empty());
        // Interruptions change nothing, however many come in a row. One run is longer than
        // what a task may repeat in one turn.
        let steps = pieces.enumerate().flat_map(|(index, piece)| {
            let interrupts = match index {
                _ if !split => 0,
                0 if data.len() % 8 == 0 => 100,
                _ => piece.len() % 3,
            };
            let interrupts = std::iter::repeat_with(|| Step::Interrupt).take(interrupts);
            interrupts.chain([Step::Data(piece.to_vec())])
        });
        let (mut stream, output) = Script::new(steps);
        if split {
            stream.write_size = 1 + usize::from(delivery.cuts.last().copied().unwrap_or(0));
            // More in a row than a task may repeat in one turn.
            stream.interrupts = Some(100);
            stream.vectored = data.first().is_some_and(|first| first & 0x40 != 0);
        }
        let mut config = ServerConfig::default();
        config.limits = delivery.limits;
        let result = within(ServerConnection::new(stream, config).run(&reply));

        let bytes = output.bytes();
        let mut out = &bytes[..];
        statuses.clear();
        let mut open = true;
        for message in &parsed.messages {
            let error = parsed.error.map(|error| error.status());
            // Permission is sent only if no part of the body has arrived.
            if waits(message) {
                out = out.strip_prefix(INTERIM).unwrap_or(out);
            }
            let Some((response, keep)) = answer(message, error) else {
                open = false;
                assert!(result.is_err());
                break;
            };
            statuses.push(
                response
                    .as_ref()
                    .map_or_else(|s| s.code(), |r| r.status.code()),
            );
            assert!(response.is_ok() || result.is_err());
            take(&mut out, response, Some(&message.head), keep);
            open = keep;
            if !open {
                break;
            }
        }
        if let (true, Some(error)) = (open, parsed.error) {
            statuses.push(error.status().code());
            assert!(result.is_err());
            take(&mut out, Err(error.status()), None, false);
        } else if open {
            assert_eq!(result.is_err(), parsed.partial);
        }
        assert!(out.is_empty(), "output after the last response");
    }
    statuses
}
