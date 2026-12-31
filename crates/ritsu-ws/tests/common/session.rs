//! Compare a whole session with the reference decoder. The connection echoes
//! every message and may close first. Shared by a test and /fuzz.
use super::{
    common::{within, Script, Step},
    properties::{cuts, raw, reference},
};
use ritsu_ws::{
    frame::{Event, Limits, ProtocolError, Role},
    CloseCode, CloseFrame, Config, Error, Message, WebSocket,
};
use std::num::NonZeroUsize;

/// An input and what the reference decoder makes of it.
pub struct Case {
    pub role: Role,
    pub config: Config,
    /// The input as it arrives. None is empty, since that would be the end.
    pub pieces: Vec<Vec<u8>>,
    /// Bytes that one write takes.
    pub write_size: usize,
    /// Close after this many messages.
    pub leave: Option<usize>,
    messages: Vec<Message>,
    pings: Vec<Vec<u8>>,
    peer: Option<Option<CloseFrame>>,
    error: Option<ProtocolError>,
}

/// What the connection has reported in the end, and the status of the peer.
pub type End = (Result<Option<Message>, Error>, Option<CloseFrame>);

pub fn own() -> CloseFrame {
    CloseFrame::new(CloseCode::GOING_AWAY, "bye").unwrap()
}

impl Case {
    /// The input is that of ws_frames. Two unused parts of its first byte tell
    /// whether this side closes and after how many messages.
    pub fn new(data: &[u8]) -> Option<Self> {
        let (role, limits, sizes, bytes) = raw::split(data)?;
        let leave = (data[0] & 0x20 != 0).then_some(usize::from(data[0] >> 3 & 3));
        let last = usize::from(sizes.last().copied().unwrap_or(u8::MAX));

        let ends = cuts(bytes.len(), sizes).into_iter().chain([bytes.len()]);
        let mut start = 0;
        let pieces = ends.map(|end| bytes[std::mem::replace(&mut start, end)..end].to_vec());
        let pieces = pieces.filter(|piece| !piece.is_empty()).collect();
        let mut config = Config::default();
        config.limits = limits;
        config.fragment_size = NonZeroUsize::new(1 + last);

        let (events, error, _) = reference(role, limits, bytes);
        let mut messages = Vec::new();
        let mut pings = Vec::new();
        let mut peer = None;
        for event in events {
            match event {
                Event::Message(message) => messages.push(message),
                Event::Ping(payload) => pings.push(payload),
                Event::Pong(_) => (),
                Event::Close(frame) => peer = Some(frame),
            }
        }
        Some(Self {
            role,
            config,
            pieces,
            write_size: 1 + last,
            leave: leave.filter(|&count| count <= messages.len()),
            messages,
            pings,
            peer,
            error,
        })
    }

    /// Whether a message sent after this many received ones is refused.
    pub fn closing(&self, received: usize) -> bool {
        self.leave.is_some_and(|count| count <= received)
    }

    /// Compare the session and its output with the reference decoder.
    pub fn check(self, received: Vec<Message>, end: End, output: &[u8]) -> Vec<&'static str> {
        let (result, status) = end;
        let Self {
            role,
            leave,
            mut messages,
            pings,
            peer,
            error,
            ..
        } = self;
        assert_eq!(received, messages);
        assert_eq!(status, peer.clone().flatten());
        match &result {
            Ok(end) => assert!(end.is_none() && peer.is_some()),
            Err(Error::Protocol(found)) => assert_eq!(Some(*found), error),
            Err(Error::Eof) => assert!(peer.is_none() && error.is_none()),
            Err(other) => panic!("{other:?}"),
        }

        let other = match role {
            Role::Client => Role::Server,
            Role::Server => Role::Client,
        };
        let (sent, wrong, whole) = reference(other, Limits::default(), output);
        // A peer that leaves without a close frame may miss the last frames, which
        // `recv` does not wait for.
        let lost = matches!(result, Err(Error::Eof));
        assert!(wrong.is_none(), "illegal output: {wrong:?}");
        assert!(whole || lost, "a torn frame");
        let mut echoes = Vec::new();
        let mut pings = pings.into_iter();
        let mut closed = None;
        let mut seen = Vec::new();
        for event in sent {
            match event {
                Event::Message(message) => echoes.push(message),
                // Not every ping needs an answer, but answers keep the order.
                Event::Pong(payload) => {
                    assert!(pings.any(|ping| ping == payload), "an answer to no ping");
                    seen.push("pong");
                }
                Event::Close(frame) => closed = Some(frame),
                Event::Ping(_) => panic!("a ping without silence"),
            }
        }
        messages.truncate(leave.unwrap_or(usize::MAX));
        assert_eq!(echoes, messages);
        let bare = |code| CloseFrame::new(code, "").unwrap();
        let answer = match (&peer, error) {
            _ if leave.is_some() => Some(Some(own())),
            (Some(frame), _) => Some(frame.as_ref().map(|f| bare(f.code()))),
            (None, Some(error)) => Some(Some(bare(error.close_code()))),
            (None, None) => None,
        };
        assert!(closed == answer || (lost && closed.is_none()), "{closed:?}");

        seen.extend((!echoes.is_empty()).then_some("echo"));
        seen.extend(leave.map(|_| "closed first"));
        seen.push(match result {
            Ok(_) => "closed",
            Err(Error::Protocol(_)) => "refused",
            Err(_) => "lost",
        });
        seen
    }
}

/// Returns what happened.
pub fn exercise(data: &[u8]) -> Vec<&'static str> {
    let Some(case) = Case::new(data) else {
        return Vec::new();
    };
    let (mut stream, output) = Script::new(case.pieces.iter().cloned().map(Step::Data));
    stream.write_size = case.write_size;
    // More in a row than a task may repeat in one turn.
    stream.interrupts = (data.len() % 2 == 0).then_some(100);
    let (received, result, status) = within(async {
        let mut socket =
            WebSocket::new(stream, case.role, case.config.clone(), Vec::new()).unwrap();
        let mut received = Vec::new();
        let result = loop {
            if case.leave == Some(received.len()) {
                socket.start_close(own());
            }
            match socket.recv().await {
                Ok(Some(message)) => {
                    let closing = case.closing(received.len());
                    let sent = match &message {
                        Message::Text(text) => socket.send(text.as_str()).await,
                        Message::Binary(data) => socket.send(&data[..]).await,
                    };
                    assert_eq!(matches!(sent, Err(Error::Closed)), closing);
                    assert_eq!(sent.is_err(), closing);
                    received.push(message);
                }
                end => break end,
            }
        };
        (received, result, socket.peer_close().cloned())
    });
    case.check(received, (result, status), &output.bytes())
}
