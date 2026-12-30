//! Receive termination is separate from failure of the write direction.
use super::{Error, ErrorKind, Instant, IoError, Message, ProtocolError};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, Clone, Copy)]
pub(crate) enum Outcome {
    Closed,
    Protocol(ProtocolError),
    Eof,
    Io(ErrorKind),
    CloseTimeout,
    IdleTimeout,
    MessageTimeout,
}

#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, Clone, Copy)]
pub(crate) enum Stop {
    Io(ErrorKind),
    Stalled,
    CloseTimeout,
    Ended,
}

#[cfg_attr(verus_only, verus_verify)]
impl Outcome {
    #[cfg_attr(verus_only, verus_spec(r => requires
        forall|k: ErrorKind| call_requires(io, (k,)),
        forall|k: ErrorKind, e: IoError| call_ensures(io, (k,), e) ==> e == k,
        ensures r == match self {
            Self::Closed => Ok(None), Self::Eof => Err(Error::Eof),
            Self::Protocol(e) => Err(Error::Protocol(e)), Self::Io(k) => Err(Error::Io(k)),
            Self::CloseTimeout => Err(Error::CloseTimeout), Self::IdleTimeout => Err(Error::IdleTimeout),
            Self::MessageTimeout => Err(Error::MessageTimeout),
        },
    ))]
    pub(crate) fn report(
        self,
        io: impl FnOnce(ErrorKind) -> IoError,
    ) -> Result<Option<Message>, Error> {
        Err(match self {
            Self::Closed => return Ok(None),
            Self::Protocol(error) => Error::Protocol(error),
            Self::Eof => Error::Eof,
            Self::Io(kind) => Error::Io(io(kind)),
            Self::CloseTimeout => Error::CloseTimeout,
            Self::IdleTimeout => Error::IdleTimeout,
            Self::MessageTimeout => Error::MessageTimeout,
        })
    }
}

#[cfg_attr(verus_only, verus_spec(r => requires
    forall|k: ErrorKind| call_requires(io, (k,)),
    forall|k: ErrorKind, e: IoError| call_ensures(io, (k,), e) ==> e == k,
    ensures r == match stop {
        None => Ok(()), Some(Stop::Io(k)) => Err(Error::Io(k)),
        Some(Stop::Stalled) => Err(Error::SendTimeout), Some(Stop::Ended) => Err(Error::Closed),
        Some(Stop::CloseTimeout) => Err(Error::CloseTimeout),
    },
))]
pub(crate) fn usable(
    stop: Option<Stop>,
    io: impl FnOnce(ErrorKind) -> IoError,
) -> Result<(), Error> {
    Err(match stop {
        None => return Ok(()),
        Some(Stop::Io(kind)) => Error::Io(io(kind)),
        Some(Stop::Stalled) => Error::SendTimeout,
        Some(Stop::CloseTimeout) => Error::CloseTimeout,
        Some(Stop::Ended) => Error::Closed,
    })
}

#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy)]
pub(crate) enum Phase {
    Open,
    Failed(ProtocolError),
    PeerClosed,
    /// The outcome is certain. The stream still has to learn of the end.
    Ending(Outcome, Option<Instant>),
    Over(Outcome),
}

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Shutdown {
    pub(crate) peer_closed: bool,
    pub(crate) failure: Option<ProtocolError>,
    pub(crate) stop: Option<Stop>,
    pub(crate) ending: Option<Outcome>,
    pub(crate) end_deadline: Option<Instant>,
    pub(crate) outcome: Option<Outcome>,
}

#[cfg(verus_only)]
verus! {
impl Shutdown {
    pub(crate) open spec fn wf(&self) -> bool {
        &&& self.ending.is_some() ==> self.stop.is_some()
        &&& self.outcome.is_some() ==> self.outcome == self.ending
    }
    pub(crate) open spec fn stage(&self) -> Phase {
        if self.outcome.is_some() { Phase::Over(self.outcome.unwrap()) }
        else if self.ending.is_some() { Phase::Ending(self.ending.unwrap(), self.end_deadline) }
        else if self.failure.is_some() { Phase::Failed(self.failure.unwrap()) }
        else if self.peer_closed { Phase::PeerClosed }
        else { Phase::Open }
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl Shutdown {
    #[cfg_attr(verus_only, verus_spec(r => ensures r.wf(), r.stage() == Phase::Open,
        !r.peer_closed, r.stop.is_none(), r.end_deadline.is_none()))]
    pub(crate) fn new() -> Self {
        Self {
            peer_closed: false,
            failure: None,
            stop: None,
            ending: None,
            end_deadline: None,
            outcome: None,
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures r == self.stage()))]
    pub(crate) fn phase(&self) -> Phase {
        if let (None, Some(outcome)) = (self.outcome, self.ending) {
            return Phase::Ending(outcome, self.end_deadline);
        }
        match (self.outcome, self.failure) {
            (Some(outcome), _) => Phase::Over(outcome),
            (None, Some(error)) => Phase::Failed(error),
            (None, None) if self.peer_closed => Phase::PeerClosed,
            _ => Phase::Open,
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures
        r == old(self).stop.is_none(), final(self).stop == if r { Some(stop) } else { old(self).stop },
        *final(self) == (Shutdown { stop: final(self).stop, ..*old(self) }),
    ))]
    pub(crate) fn halt(&mut self, stop: Stop) -> bool {
        if self.stop.is_some() {
            return false;
        }
        self.stop = Some(stop);
        true
    }

    // A peer that already shut its stream does not need a reply. An earlier
    // write failure was reported to the writer, not the receiving side.
    #[cfg_attr(verus_only, verus_spec(r => ensures r == if sent || self.stop is Some &&
        (self.stop.unwrap() is Io || self.stop.unwrap() == Stop::Stalled) {
            Outcome::Closed
        } else { Outcome::CloseTimeout }))]
    pub(crate) fn peer_result(&self, sent: bool) -> Outcome {
        if sent || matches!(self.stop, Some(Stop::Io(_) | Stop::Stalled)) {
            Outcome::Closed
        } else {
            Outcome::CloseTimeout
        }
    }

    /// After a proper close, the rest of its time is available.
    #[cfg_attr(verus_only, verus_spec(requires old(self).wf(), old(self).ending.is_none(), old(self).stop.is_some(),
        ensures final(self).wf(), final(self).stage() == Phase::Ending(result, final(self).end_deadline), final(self).stop == old(self).stop,
        final(self).failure == old(self).failure, final(self).peer_closed == old(self).peer_closed,
        final(self).end_deadline == if (result == Outcome::Closed || result is Protocol) && close.is_some() &&
            (least.is_none() || close.unwrap() > least.unwrap()) { close } else { least },
    ))]
    pub(crate) fn decide(
        &mut self,
        result: Outcome,
        least: Option<Instant>,
        close: Option<Instant>,
    ) {
        self.ending = Some(result);
        self.end_deadline = match (result, close) {
            (Outcome::Closed | Outcome::Protocol(_), Some(c)) => match least {
                Some(l) if l > c => Some(l),
                _ => Some(c),
            },
            _ => least,
        };
    }

    #[cfg_attr(verus_only, verus_spec(requires old(self).wf(), old(self).stage() == Phase::Ending(result, old(self).end_deadline),
        ensures final(self).wf(), final(self).stage() == Phase::Over(result),
        *final(self) == (Shutdown { outcome: Some(result), ..*old(self) }),
    ))]
    pub(crate) fn finished(&mut self, result: Outcome) {
        self.outcome = Some(result);
    }
}
