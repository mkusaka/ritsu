//! Server-side receive state. Use one `Peer` per connection and one `Request`
//! per client bidirectional stream. Never reuse state across connections.
use super::{frame, varint, Error};
#[cfg(verus_only)]
use crate::*;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Role of a peer unidirectional stream.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Uni {
    /// Carries settings and connection management.
    Control,
    /// Peer QPACK instructions.
    Encoder,
    /// Peer QPACK feedback.
    Decoder,
    /// Discard or stop reading this extension stream.
    Ignore,
}

/// Registrations persist until connection teardown, including after a reset.
#[cfg_attr(verus_only, verus_verify)]
pub struct Peer {
    control: bool,
    encoder: bool,
    decoder: bool,
    settings: bool,
    goaway: Option<u64>,
    max_push: Option<u64>,
    failure: Option<Error>,
}

/// The role of the next HEADERS block depends on this stage.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Awaiting the request head.
    Initial,
    /// Accepting DATA or trailers.
    Body,
    /// Only extensions and FIN remain legal.
    Trailers,
    /// Delivery already granted.
    Delivered,
}

/// One ordered request stream. The decoded body budget is 1 MiB.
#[cfg_attr(verus_only, verus_verify)]
pub struct Request {
    stage: Stage,
    expected: Option<u64>,
    total: u64,
    failure: Option<Error>,
}

#[cfg(verus_only)]
verus! {
    pub closed spec fn peer(q: Peer) -> State {
        if let Some(e) = q.failure { State::Failed(e) }
        else { State::Control(q.control,q.encoder,q.decoder,q.settings,q.goaway,q.max_push) }
    }
    pub closed spec fn request(q: Request) -> State {
        if let Some(e) = q.failure { State::Failed(e) }
        else { State::Request(q.stage,q.expected,q.total) }
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl Peer {
    /// Start with no peer streams. QUIC may present them in any order.
    #[cfg_attr(verus_only, verus_spec(q =>
        ensures peer(q) == State::Control(false,false,false,false,None,None),
        no_unwind
    ))]
    pub fn start() -> Self {
        Self {
            control: false,
            encoder: false,
            decoder: false,
            settings: false,
            goaway: None,
            max_push: None,
            failure: None,
        }
    }

    /// Register one stream type. On a short read retry the same prefix.
    #[cfg_attr(verus_only, verus_spec(r =>
        ensures (peer(*final(self)), opening(r)) == register(peer(*old(self)),input@),
        no_unwind
    ))]
    pub fn open<'a>(&mut self, input: &'a [u8]) -> Result<Option<(Uni, &'a [u8])>, Error> {
        if let Some(e) = self.failure {
            return Err(e);
        }
        let Some((kind, rest)) = varint::decode(input) else {
            return Ok(None);
        };
        let role = match kind {
            0 if !self.control => {
                self.control = true;
                Uni::Control
            }
            2 if !self.encoder => {
                self.encoder = true;
                Uni::Encoder
            }
            3 if !self.decoder => {
                self.decoder = true;
                Uni::Decoder
            }
            0..=3 => {
                self.failure = Some(Error::StreamCreation);
                return Err(Error::StreamCreation);
            }
            _ => Uni::Ignore,
        };
        Ok(Some((role, rest)))
    }

    /// Report FIN or reset of a typed unidirectional stream.
    #[cfg_attr(verus_only, verus_spec(r =>
        ensures match peer(*old(self)) {
            State::Failed(e) => r == Err(e) && peer(*final(self)) == State::Failed(e),
            q => if role == Uni::Ignore { r == Ok(()) && peer(*final(self)) == q }
                else { r == Err(Error::ClosedCritical) && peer(*final(self)) == State::Failed(Error::ClosedCritical) },
        },
        no_unwind
    ))]
    pub fn close(&mut self, role: Uni) -> Result<(), Error> {
        if let Some(e) = self.failure {
            return Err(e);
        }
        if matches!(role, Uni::Ignore) {
            return Ok(());
        }
        self.failure = Some(Error::ClosedCritical);
        Err(Error::ClosedCritical)
    }

    /// Read one control frame after `open`. Ignore extension events. The
    /// client GOAWAY value is a push ID, not a request stream ID.
    #[cfg_attr(verus_only, verus_spec(r =>
        ensures (peer(*final(self)), decoded(r)) == read(peer(*old(self)),input@,None),
        no_unwind
    ))]
    pub fn control<'a>(
        &mut self,
        input: &'a [u8],
    ) -> Result<Option<(frame::Frame<'a>, &'a [u8])>, Error> {
        if let Some(e) = self.failure {
            return Err(e);
        }
        match frame::decode(input) {
            Ok(Some((f, rest))) => match self.apply(f.kind, f.parameter) {
                Ok(()) => Ok(Some((f, rest))),
                Err(e) => Err(e),
            },
            Ok(None) => Ok(None),
            Err(e) => {
                self.failure = Some(e);
                Err(e)
            }
        }
    }

    #[cfg_attr(verus_only, verus_spec(r =>
        requires old(self).failure.is_none(),
        ensures peer(*final(self)) == advance(peer(*old(self)),kind,0,param,None),
            r == match peer(*final(self)) { State::Failed(e) => Err(e), _ => Ok(()) },
        no_unwind
    ))]
    fn apply(&mut self, kind: u64, param: Option<u64>) -> Result<(), Error> {
        let error = if !self.control {
            Error::StreamCreation
        } else if !self.settings {
            if kind == 4 {
                self.settings = true;
                return Ok(());
            }
            Error::MissingSettings
        } else {
            match kind {
                7 => {
                    if let Some(id) = param {
                        if !matches!(self.goaway, Some(last) if id > last) {
                            self.goaway = Some(id);
                            return Ok(());
                        }
                    }
                    Error::Id
                }
                13 => {
                    if let Some(id) = param {
                        if !matches!(self.max_push, Some(last) if id < last) {
                            self.max_push = Some(id);
                            return Ok(());
                        }
                    }
                    Error::Id
                }
                // No push was ever promised by this server.
                3 => Error::Id,
                0..=9 => Error::Unexpected,
                _ => return Ok(()),
            }
        };
        self.failure = Some(error);
        Err(error)
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl Request {
    /// Begin one new request, not a retry of a previously delivered stream.
    #[cfg_attr(verus_only, verus_spec(q => ensures request(q) == State::Request(Stage::Initial,None,0), no_unwind))]
    pub fn start() -> Self {
        Self {
            stage: Stage::Initial,
            expected: None,
            total: 0,
            failure: None,
        }
    }

    /// Select the QPACK block budget before validating a HEADERS frame.
    #[cfg_attr(verus_only, verus_spec(r => ensures match request(*self) {
        State::Request(stage,_,_) => r == stage, _ => true,
    }, no_unwind))]
    pub fn stage(&self) -> Stage {
        self.stage
    }

    /// Peek with `frame::decode` to validate HEADERS, then pass the agreed
    /// Content-Length (None for absence) with that frame. Ignored on other
    /// frames. Extensions have no effect. Only `finish` grants delivery.
    #[cfg_attr(verus_only, verus_spec(r =>
        ensures (request(*final(self)), decoded(r)) == read(request(*old(self)),input@,length),
        no_unwind
    ))]
    pub fn receive<'a>(
        &mut self,
        input: &'a [u8],
        length: Option<u64>,
    ) -> Result<Option<(frame::Frame<'a>, &'a [u8])>, Error> {
        if let Some(e) = self.failure {
            return Err(e);
        }
        match frame::decode(input) {
            Ok(Some((f, rest))) => match self.apply(f.kind, f.payload.len() as u64, length) {
                Ok(()) => Ok(Some((f, rest))),
                Err(e) => Err(e),
            },
            Ok(None) => Ok(None),
            Err(e) => {
                self.failure = Some(e);
                Err(e)
            }
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures match r {
        Ok(stage) => match request(*self) { State::Request(s,_,_) => s == stage, _ => false },
        Err(e) => request(*self) == State::Failed(e),
    }, no_unwind))]
    pub(crate) fn status(&self) -> Result<Stage, Error> {
        match self.failure {
            Some(e) => Err(e),
            None => Ok(self.stage),
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures request(*final(self)) == State::Failed(e), r == e, no_unwind))]
    pub(crate) fn reject(&mut self, e: Error) -> Error {
        self.failure = Some(e);
        e
    }

    #[cfg_attr(verus_only, verus_spec(r =>
        requires !(request(*old(self)) is Failed),
        ensures request(*final(self)) == advance(request(*old(self)),kind,n as int,None,length),
            r == match request(*final(self)) { State::Failed(e) => Err(e), _ => Ok(()) },
        no_unwind
    ))]
    pub(crate) fn apply(&mut self, kind: u64, n: u64, length: Option<u64>) -> Result<(), Error> {
        let error = match (self.stage, kind) {
            (Stage::Delivered, _) => Error::Unexpected,
            (Stage::Initial, 1) => {
                self.stage = Stage::Body;
                self.expected = length;
                self.total = 0;
                return Ok(());
            }
            (Stage::Body, 0) => {
                if let Some(max) = self.expected {
                    if self.total > max || n > max - self.total {
                        self.failure = Some(Error::Message);
                        return Err(Error::Message);
                    }
                }
                if n > 1_048_576 || self.total > 1_048_576 - n {
                    Error::ExcessiveLoad
                } else {
                    self.total += n;
                    return Ok(());
                }
            }
            (Stage::Body, 1) => {
                if length.is_some() || !self.complete() {
                    Error::Message
                } else {
                    self.stage = Stage::Trailers;
                    return Ok(());
                }
            }
            (_, 0..=9 | 13) => Error::Unexpected,
            _ => return Ok(()),
        };
        self.failure = Some(error);
        Err(error)
    }

    #[cfg_attr(verus_only, verus_spec(r =>
        ensures r == (self.expected.is_none() || self.expected.unwrap() == self.total),
        no_unwind
    ))]
    fn complete(&self) -> bool {
        !matches!(self.expected, Some(n) if n != self.total)
    }

    /// Report FIN after draining complete frames. Pass the unconsumed prefix,
    /// empty at a clean boundary. Only `Ok(true)` grants one delivery.
    #[cfg_attr(verus_only, verus_spec(r =>
        ensures (request(*final(self)), r) == finish(request(*old(self)),rest.len() > 0),
        no_unwind
    ))]
    pub fn finish(&mut self, rest: &[u8]) -> Result<bool, Error> {
        if let Some(e) = self.failure {
            return Err(e);
        }
        if matches!(self.stage, Stage::Delivered) {
            return Ok(false);
        }
        let e = if !rest.is_empty() {
            Error::Frame
        } else if matches!(self.stage, Stage::Initial) {
            Error::Incomplete
        } else if !self.complete() {
            Error::Message
        } else {
            self.stage = Stage::Delivered;
            return Ok(true);
        };
        self.failure = Some(e);
        Err(e)
    }
}
