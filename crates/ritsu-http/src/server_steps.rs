//! HTTP/1 response and return-to-parser decisions, between I/O operations.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(total => ensures
    total == if before + added > u64::MAX { u64::MAX } else { (before + added) as u64 },
))]
pub(super) fn credit(before: u64, added: u64) -> u64 {
    before.saturating_add(added)
}

// Retain the charge even on rejection: the decoder already consumed it.
#[cfg_attr(verus_only, verus_spec(ok => ensures
    *final(received) == if *old(received) + added > u64::MAX { u64::MAX } else { (*old(received) + added) as u64 },
    ok == match limit { None => true, Some(max) => *old(received) + added + remaining <= max },
))]
pub(super) fn account(received: &mut u64, added: u64, remaining: u64, limit: Option<u64>) -> bool {
    let before = *received;
    *received = credit(before, added);
    match limit {
        None => true,
        Some(max) => before <= max && added <= max - before && remaining <= max - *received,
    }
}

/// A caught panic is a failure even if the exchange was already returned.
#[cfg_attr(verus_only, verus_spec(out => ensures
    out.is_none() <==> outcome.is_some() && outcome.unwrap().is_ok(),
    out == match outcome { None => Some(panicked), Some(Err(e)) => Some(e), Some(Ok(())) => None },
))]
pub(super) fn failure<E>(outcome: Option<Result<(), E>>, panicked: E) -> Option<E> {
    match outcome {
        Some(Ok(())) => None,
        Some(Err(error)) => Some(error),
        None => Some(panicked),
    }
}

#[cfg_attr(verus_only, verus_spec(ensures
    *final(failure) == Some(status), !*final(keep),
))]
pub(super) fn reject<S>(failure: &mut Option<S>, keep: &mut bool, status: S) {
    *failure = Some(status);
    *keep = false;
}

/// The handler either returns its one connection or takes it out of HTTP.
#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Slot<T> {
    Lent,
    Waiting,
    Returned(T),
    Taken,
}

impl<T> Slot<T> {
    #[cfg_attr(verus_only, verus_spec(wake =>
        requires matches!(*old(self), Slot::Lent | Slot::Waiting),
            !matches!(value, Slot::Lent | Slot::Waiting),
        ensures *final(self) == value, wake == (*old(self) == Slot::Waiting),
    ))]
    pub(super) fn settle(&mut self, value: Self) -> bool {
        let wake = matches!(self, Self::Waiting);
        *self = value;
        wake
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures out == *old(self),
        *final(self) == if matches!(out, Slot::Lent | Slot::Waiting) { Slot::Waiting } else { Slot::Lent },
    ))]
    pub(super) fn collect(&mut self) -> Self {
        let mut slot = if matches!(self, Self::Lent | Self::Waiting) {
            Self::Waiting
        } else {
            Self::Lent
        };
        std::mem::swap(self, &mut slot);
        slot
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Sending {
    NotStarted,
    Fixed(u64),
    Chunked,
    UntilClose,
    Discard,
    Complete,
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Next {
    Stop,
    Close,
    Drain(u64),
    Reuse,
}

#[cfg_attr(verus_only, verus_spec(ok => ensures ok == (done && !shutdown)))]
pub(super) fn reuse(done: bool, shutdown: bool) -> bool {
    done && !shutdown
}

// None is the decoder's End, not a request for more input (Some(0)).
#[cfg_attr(verus_only, verus_spec(out => ensures
    match data {
        None => out == Next::Reuse,
        Some(n) => if n <= left { out == Next::Drain((left-n) as u64) }
                   else { out == Next::Close },
    },
))]
pub(super) fn drain(left: u64, data: Option<u64>) -> Next {
    match data {
        None => Next::Reuse,
        Some(n) => match left.checked_sub(n) {
            Some(rest) => Next::Drain(rest),
            None => Next::Close,
        },
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    out == (persistent && !expect && !shutdown && young && (streamed || remaining <= budget)),
))]
pub(super) fn eligible(
    persistent: bool,
    expect: bool,
    shutdown: bool,
    young: bool,
    streamed: bool,
    remaining: u64,
    budget: u64,
) -> bool {
    persistent && !expect && !shutdown && young && (streamed || remaining <= budget)
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Write {
    Skip,
    Raw,
    Chunk,
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Route {
    Connect,
    Unsupported,
}

impl Sending {
    #[cfg_attr(verus_only, verus_spec(out => ensures
        out.is_err() == (*old(expect) && self != Sending::NotStarted),
        *final(expect) == out.is_err(),
        out.is_ok() ==> out.unwrap() == (*old(expect) && empty),
    ))]
    pub(super) fn permission(self, expect: &mut bool, empty: bool) -> Result<bool, &'static str> {
        if !*expect {
            return Ok(false);
        }
        if !matches!(self, Self::NotStarted) {
            return Err("the response started before the client could send its body");
        }
        *expect = false;
        Ok(empty)
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures
        out.is_ok() == (self == Sending::NotStarted && offered && done),
        out.is_ok() ==> out.unwrap() == Sending::UntilClose,
    ))]
    pub(super) fn switch(self, offered: bool, done: bool) -> Result<Self, &'static str> {
        if !matches!(self, Self::NotStarted) {
            Err("the response has already started")
        } else if !offered {
            Err("the client did not offer this protocol")
        } else if !done {
            Err("the request body has not been read")
        } else {
            Ok(Self::UntilClose)
        }
    }

    /// Choose the advertised framing before encoding can fail. HEAD suppresses
    /// the payload only after encoding the same fields as an ordinary request.
    #[cfg_attr(verus_only, verus_spec(out => ensures
        out.is_ok() == (self == Sending::NotStarted && code >= 200 &&
            ((code != 204 && code != 205 && code != 304) || length == Some(0u64))),
        out.is_ok() ==> out.unwrap() == if code == 204 || code == 304 { Sending::Discard }
            else { match length { Some(n) => Sending::Fixed(n), None => if modern { Sending::Chunked } else { Sending::UntilClose } } },
    ))]
    pub(super) fn plan(
        self,
        code: u16,
        length: Option<u64>,
        modern: bool,
    ) -> Result<Self, &'static str> {
        if !matches!(self, Self::NotStarted) {
            return Err("the response has already started");
        }
        if code < 200 {
            return Err("a response needs a final status");
        }
        let empty = matches!(code, 204 | 304);
        if (empty || code == 205) && !matches!(length, Some(0)) {
            return Err("this status does not allow a body");
        }
        Ok(match length {
            _ if empty => Self::Discard,
            Some(n) => Self::Fixed(n),
            None if modern => Self::Chunked,
            None => Self::UntilClose,
        })
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures
        out == if head { Sending::Discard } else { self },
    ))]
    pub(super) fn payload(self, head: bool) -> Self {
        if head {
            Self::Discard
        } else {
            self
        }
    }

    /// A successful debit precedes a send. An interrupted send poisons the transport.
    #[cfg_attr(verus_only, verus_spec(out => ensures
        out.is_ok() ==> out.unwrap() == match *old(self) {
            Sending::Discard => Write::Skip, Sending::Chunked => Write::Chunk, _ => Write::Raw,
        },
        out.is_ok() == match *old(self) {
            Sending::NotStarted | Sending::Complete => false,
            Sending::Fixed(left) => n <= left,
            _ => true,
        },
        match *old(self) {
            Sending::Fixed(left) if n <= left => *final(self) == Sending::Fixed((left-n) as u64),
            _ => *final(self) == *old(self),
        },
    ))]
    pub(super) fn debit(&mut self, n: u64) -> Result<Write, &'static str> {
        match self {
            Self::NotStarted => Err("the response has not started"),
            Self::Complete => Err("the response is complete"),
            Self::Discard => Ok(Write::Skip),
            Self::Chunked => Ok(Write::Chunk),
            Self::UntilClose => Ok(Write::Raw),
            Self::Fixed(left) => match left.checked_sub(n) {
                Some(rest) => {
                    *left = rest;
                    Ok(Write::Raw)
                }
                None => Err("the body exceeds its length"),
            },
        }
    }

    /// Does finishing require writing the terminal chunk?
    #[cfg_attr(verus_only, verus_spec(out => ensures
        out.is_ok() == match self {
            Sending::NotStarted => false, Sending::Fixed(n) => n == 0, _ => true,
        },
        out.is_ok() ==> out.unwrap() == (self == Sending::Chunked),
    ))]
    pub(super) fn finish(self) -> Result<bool, &'static str> {
        match self {
            Self::NotStarted => Err("the response has not started"),
            Self::Fixed(1..) => Err("the body is shorter than its length"),
            Self::Chunked => Ok(true),
            _ => Ok(false),
        }
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures
        out == Next::Stop <==> self != Sending::Complete || gone || broken || unflushed,
        out != Next::Stop ==> out == if clean && keep { Next::Drain(budget) } else { Next::Close },
    ))]
    pub(super) fn conclude(
        self,
        gone: bool,
        broken: bool,
        unflushed: bool,
        clean: bool,
        keep: bool,
        budget: u64,
    ) -> Next {
        if gone || broken || unflushed || !matches!(self, Self::Complete) {
            Next::Stop
        } else if clean && keep {
            Next::Drain(budget)
        } else {
            Next::Close
        }
    }
}
