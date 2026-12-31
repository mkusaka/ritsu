//! A request whose body is sent while the bytes of a hostile server arrive.
//! Shared by a test and /fuzz.
use super::{
    common::{within, Script, Step},
    properties::receive,
};
use ritsu::stream;
use ritsu_http::{
    proto::{Framing, Headers, Method, RequestParser, ResponseParser},
    Body, ClientConnection, ConnectionConfig,
};

/// Interim responses that a client accepts before the final one.
const MAX_INTERIM: usize = 16;

/// The first byte chooses a body of known length, a server that holds back the
/// second part of its answer until the whole request has arrived, interrupted
/// and dropped reads, and in its high bits the number of pieces of the body. The next
/// bytes are the size of a write, of the first read, and of each piece. The rest
/// is the answer. Returns what happened.
pub fn exercise(data: &[u8]) -> Vec<&'static str> {
    let [first, writes, cut, rest @ ..] = data else {
        return Vec::new();
    };
    let bit = |n: u8| first >> n & 1 != 0;
    let (known, held, interrupted, cancel) = (bit(0), bit(1), bit(2), bit(3));
    let (sizes, input) = rest.split_at(usize::from(first >> 4).min(rest.len()));
    let body: Vec<Vec<u8>> = (sizes.iter().zip(b'a'..))
        .map(|(&size, letter)| vec![letter; usize::from(size) * 16])
        .collect();
    let whole = body.concat();

    let config = ConnectionConfig::default();
    let limits = config.limits;
    let answer = |input: &[u8]| {
        let answers = receive::<ResponseParser>([input], limits, usize::MAX).messages;
        let mut answers = answers.into_iter().enumerate();
        let answer = answers.find(|(_, answer)| {
            let status = answer.head.status;
            !status.is_informational() || status.code() == 101
        });
        let answer = answer.filter(|(interim, _)| *interim <= MAX_INTERIM);
        let answer = answer.map(|(_, answer)| answer);
        answer.filter(|answer| answer.head.status.code() != 101)
    };
    let expected = answer(input);
    // The answer is also whole without the last byte, so more follows it.
    let more = expected.as_ref().is_some_and(|expected| {
        expected.framing != Framing::UntilClose
            && answer(&input[..input.len() - 1]).is_some_and(|answer| answer.complete)
    });

    let (start, end) = input.split_at(usize::from(*cut).min(input.len()));
    let mut steps = Vec::new();
    if interrupted {
        steps.push(Step::Interrupt);
    }
    // An empty read would be the end of the stream.
    if !start.is_empty() {
        steps.push(Step::Data(start.to_vec()));
    }
    let last = if known { "\r\n\r\n" } else { "\r\n0\r\n\r\n" };
    // Without a piece, the last chunk directly follows the head.
    steps.push(match held && !end.is_empty() {
        true if whole.is_empty() => Step::After("\r\n\r\n", end.to_vec()),
        true => Step::After(last, end.to_vec()),
        false if end.is_empty() => Step::Interrupt,
        false => Step::Data(end.to_vec()),
    });
    let (mut script, output) = Script::new(steps);
    script.write_size = 1 + usize::from(*writes) * 4;

    let mut seen = Vec::new();
    within(async {
        let mut c = ClientConnection::new(script, config);
        let headers = Headers::from_pairs([("Host", "a")]).unwrap();
        let length = known.then_some(whole.len() as u64);
        let body = Body::stream(length, stream::iter(body.into_iter().map(Ok)));
        let head = c.send(&Method::Post, "/", &headers, body).await;
        let (Ok(head), Some(expected)) = (&head, &expected) else {
            assert_eq!(head.is_ok(), expected.is_some(), "{head:?} {expected:?}");
            seen.push("refused");
            return;
        };
        assert_eq!(*head, expected.head);
        let mut received = Vec::new();
        let mut piece = [0; 200];
        let end = loop {
            match finish!(cancel, c.read(&mut piece)) {
                Ok(0) => break Ok(()),
                Ok(count) => received.extend_from_slice(&piece[..count]),
                Err(error) => break Err(error),
            }
        };
        assert_eq!(received, expected.body);
        assert_eq!(end.is_ok(), expected.complete, "{end:?}");
        if end.is_err() {
            assert!(!c.is_reusable());
            seen.push("broken");
            return;
        }
        // Bytes after the answer end the connection, unless they are still on
        // their way.
        if let Err(error) = finish!(cancel, c.finish_request()) {
            assert!(more, "{error:?}");
            assert!(!c.is_reusable());
            seen.push("more");
            return;
        }
        let open = head.wants_keep_alive() && expected.framing != Framing::UntilClose;
        assert!(open || !c.is_reusable());
        seen.push("answered");
    });

    let output = output.bytes();
    let sent = receive::<RequestParser>([&output[..]], limits, usize::MAX);
    assert_eq!(sent.error, None);
    assert!(sent.messages.len() <= 1, "more than one request");
    if let Some(sent) = sent.messages.first() {
        assert!(whole.starts_with(&sent.body), "another body");
        assert!(!sent.complete || sent.body == whole, "a short body");
    }
    if seen == ["answered"] {
        assert!(sent.messages[0].complete, "an unfinished request");
    }
    seen
}
