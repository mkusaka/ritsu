//! Incremental encoding and decoding of frames, without I/O.
//!
//! [`Decoder`] accepts input in arbitrary pieces, joins fragments and returns
//! whole messages and control frames. [`Encoder`] writes single frames and
//! refuses sequences that a peer would have to reject.
#[cfg(verus_only)]
use crate::stream::{self, State};
use crate::{utf8::Utf8, CloseFrame, Message};
use std::fmt;

#[cfg(kani)]
#[path = "frame/kani_frame.rs"]
mod kani_frame;

#[cfg(verus_only)]
use vstd::{prelude::*, utf8::*};
#[path = "frame/mask.rs"]
mod mask;
pub use mask::apply_mask;
use mask::{extend_masked, turned};
#[path = "frame/rules.rs"]
pub(crate) mod rules;
use rules::Frame;
pub use rules::{EncodeError, Encoder, Opcode, ProtocolError, Role, MAX_CONTROL_PAYLOAD};

/// Bounds on what a peer may send. They are checked when a header arrives,
/// before its payload is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify)]
#[non_exhaustive]
pub struct Limits {
    /// The largest payload of one data frame. 16 MiB by default.
    pub max_frame: usize,
    /// The largest payload of one message, over all fragments. 16 MiB by default.
    pub max_message: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_frame: 16 << 20,
            max_message: 16 << 20,
        }
    }
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::ReservedBits => "reserved bit set",
            Self::UnknownOpcode(code) => return write!(f, "reserved opcode {code:#x}"),
            Self::FragmentedControl => "fragmented control frame",
            Self::ControlTooLong => "control frame longer than 125 bytes",
            Self::Unmasked => "unmasked frame from a client",
            Self::Masked => "masked frame from a server",
            Self::NonMinimalLength => "length not in its shortest form",
            Self::LengthOverflow => "length out of range",
            Self::UnexpectedContinuation => "continuation without a message",
            Self::UnfinishedMessage => "new message inside a fragmented one",
            Self::FrameTooBig => "frame exceeds the size limit",
            Self::MessageTooBig => "message exceeds the size limit",
            Self::InvalidUtf8 => "text is not UTF-8",
            Self::TruncatedCloseCode => "close payload of one byte",
            Self::InvalidCloseCode(code) => return write!(f, "invalid close code {code}"),
        };
        f.write_str(text)
    }
}
impl std::error::Error for ProtocolError {}

/// A complete item found by [`Decoder::decode`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify)]
pub enum Event {
    /// All fragments of a data message.
    Message(Message),
    /// Must be answered with a pong that carries the same payload.
    Ping(Vec<u8>),
    /// The answer to a ping, or unsolicited.
    Pong(Vec<u8>),
    /// The last item of a connection, possibly without a status.
    Close(Option<CloseFrame>),
}

/// Fragments joined so far.
#[cfg_attr(verus_only, verus_verify)]
enum Partial {
    Text(String, Utf8),
    Binary(Vec<u8>),
}

#[cfg_attr(verus_only, verus_verify)]
impl Partial {
    #[cfg_attr(verus_only, verus_spec(r =>
        requires match *old(self) { Partial::Text(_, u) => u.wf(), _ => true },
        ensures ({
            let b = mask::masked(old(bytes)@, key, 0);
            &&& b.len() == 0 ==> r.is_ok()
            &&& match (*old(self), *final(self)) {
                (Partial::Binary(x), Partial::Binary(y)) => r.is_ok() && y@ == x@ + b,
                (Partial::Text(s, u), Partial::Text(t, v)) => {
                    let all = u.held(&s) + b;
                    &&& r.is_ok() == crate::text::possible(all)
                    &&& r.is_err() ==> r.unwrap_err() == ProtocolError::InvalidUtf8
                    &&& crate::text::complete(all) ==> r.is_ok() && v.pending().len() == 0 && encode_utf8(t@) == all
                    &&& r.is_ok() ==> v.wf() && v.held(&t) == all
                },
                _ => false,
            }
        })
    ))]
    fn append(&mut self, key: [u8; 4], bytes: &mut [u8]) -> Result<(), ProtocolError> {
        match self {
            Partial::Text(text, state) => {
                // The check needs the plain bytes in one place.
                apply_mask(key, 0, bytes);
                #[cfg(verus_only)]
                proof! {
                    crate::text::classify(state.held(text) + bytes@);
                    if bytes@.len() == 0 {
                        crate::text::joined(text@,state.pending());
                        assert(state.held(text) + bytes@ =~= state.held(text));
                    }
                }
                if state.push(bytes, text).is_err() {
                    return Err(ProtocolError::InvalidUtf8);
                }
            }
            Partial::Binary(data) => extend_masked(data, key, bytes),
        }
        Ok(())
    }
}

/// An incremental decoder for one direction of a connection.
///
/// Memory grows with received payload, never with an announced length. Debug
/// output does not contain received payload.
#[cfg_attr(verus_only, verus_verify)]
pub struct Decoder {
    role: Role,
    limits: Limits,
    header: [u8; 14],
    filled: usize,
    frame: Option<Frame>,
    partial: Option<Partial>,
    // Payload bytes of the message, including announced ones.
    size: usize,
    control: Vec<u8>,
    failure: Option<ProtocolError>,
    closed: bool,
}

impl fmt::Debug for Decoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decoder")
            .field("role", &self.role)
            .field("limits", &self.limits)
            .field("idle", &self.is_idle())
            .field("size", &self.size)
            .field("failure", &self.failure)
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

#[cfg(verus_only)]
verus! {
impl Decoder {
    pub closed spec fn state(&self) -> State {
        State {
            role: self.role, limits: self.limits, h: self.header@.take(self.filled as int),
            frame: self.frame, size: self.size, ctrl: self.control@, closed: self.closed,
            data: match self.partial {
                Some(Partial::Text(s,u)) => Some((true,u.held(&s))),
                Some(Partial::Binary(b)) => Some((false,b@)),
                None => None,
            },
        }
    }
    pub closed spec fn failed(&self) -> Option<ProtocolError> { self.failure }
    pub closed spec fn side(&self) -> Role { self.role }
    pub open spec fn message_input(&self, w: Seq<u8>) -> bool {
        &&& self.idle() && !self.stopped() && self.failed().is_none()
        &&& rules::ready(w, self.side(), (self.bounds().max_frame, self.bounds().max_message))
        &&& w[0] == 129 ==> crate::text::complete(plain(w, self.side()))
    }
    pub closed spec fn stopped(&self) -> bool { self.closed }
    pub closed spec fn idle(&self) -> bool { self.filled == 0 && self.frame.is_none() && self.partial.is_none() }
    pub closed spec fn bounds(&self) -> Limits { self.limits }
    pub closed spec fn held(&self) -> int {
        match self.partial {
            Some(Partial::Binary(b)) => b@.len() as int,
            Some(Partial::Text(s, u)) => u.held(&s).len() as int,
            None => 0,
        }
    }
    pub closed spec fn wf(&self) -> bool {
        self.charged() && (self.frame.is_some() ==> self.frame.unwrap().received < self.frame.unwrap().length)
    }
    // Between header admission and consumption, even an empty frame is active.
    closed spec fn charged(&self) -> bool {
        &&& self.filled <= 14
        &&& self.size <= self.limits.max_message
        &&& self.control@.len() <= 125
        &&& self.held() <= self.size
        &&& match self.partial { Some(Partial::Text(_, u)) => u.wf(), _ => true }
        &&& match self.frame {
            None => self.filled < 14 && (self.partial.is_some() ==> self.held() == self.size),
            Some(f) => f.received <= f.length && match f.opcode {
                Opcode::Close | Opcode::Ping | Opcode::Pong => f.fin && f.length <= 125 &&
                    self.control@.len() == f.received && (self.partial.is_some() ==> self.held() == self.size),
                _ => self.partial.is_some() && f.length <= self.limits.max_frame &&
                    self.held() + f.length - f.received == self.size,
            },
        }
    }
}
pub open spec fn plain(w: Seq<u8>, role: Role) -> Seq<u8> {
    let payload = w.skip(rules::end(w, role));
    Seq::new(payload.len(), |i: int| payload[i] ^ rules::key_bytes(w, role)[i % 4])
}
pub open spec fn delivered(r: Result<(usize, Option<Event>), ProtocolError>, w: Seq<u8>, role: Role) -> bool {
    &&& r.is_ok() && r.unwrap().0 == w.len()
    &&& match r.unwrap().1 {
        Some(Event::Message(Message::Binary(b))) => w[0] == 130 && b@ == plain(w, role),
        Some(Event::Message(Message::Text(s))) => w[0] == 129 && encode_utf8(s@) == plain(w, role),
        _ => false,
    }
}
impl Event {
    pub open spec fn bounded(&self, max: usize) -> bool {
        match self {
            Event::Message(Message::Binary(b)) => b@.len() <= max,
            Event::Message(Message::Text(s)) => encode_utf8(s@).len() <= max,
            Event::Ping(b) | Event::Pong(b) => b@.len() <= 125,
            Event::Close(_) => true,
        }
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl Decoder {
    /// `role` is the local side, so a server expects masked frames.
    #[cfg_attr(verus_only, verus_spec(r => ensures r.wf(), r.idle(), r.side() == role, !r.stopped(), r.failed().is_none(), r.bounds() == limits, r.held() == 0,
        r.state() == (State { role, limits, h: seq![], frame: None, size: 0, data: None, ctrl: seq![], closed: false })))]
    pub fn new(role: Role, limits: Limits) -> Self {
        let decoder = Self {
            role,
            limits,
            header: [0; 14],
            filled: 0,
            frame: None,
            partial: None,
            size: 0,
            control: Vec::new(),
            failure: None,
            closed: false,
        };
        #[cfg(verus_only)]
        proof! { assert(decoder.state().h =~= seq![]); assert(decoder.control@ =~= seq![]); }
        decoder
    }

    /// Decode until one item is complete or the input is exhausted. Return the
    /// number of bytes consumed. Without an item, that is all of them.
    ///
    /// Payload bytes may be unmasked in place, so pass each byte only once. Input
    /// after a close frame is discarded. An error is final: every later call
    /// returns it again.
    #[inline]
    #[cfg_attr(verus_only, verus_spec(r =>
        requires old(self).failed().is_some() || old(self).wf(),
        ensures final(self).bounds() == old(self).bounds(),
            old(self).message_input(old(input)@) ==> delivered(r, old(input)@, old(self).side()),
            old(self).failed().is_none() ==> match r {
                Ok((n,e)) => stream::run(old(self).state(),old(input)@.take(n as int)) == stream::observe(final(self).state(),e),
                Err(e) => stream::run(old(self).state(),old(input)@) == stream::bad(e),
            },
            old(self).failed().is_some() ==> r.is_err() && r.unwrap_err() == old(self).failed().unwrap() && *final(self) == *old(self),
            r.is_err() ==> final(self).failed() == Some(r.unwrap_err()),
            old(self).stopped() && old(self).failed().is_none() ==> r == Ok((old(input).len(), None::<Event>)) && final(self).stopped(),
            r.is_ok() ==> ({
                let (n, event) = r.unwrap();
                &&& final(self).wf() && final(self).failed().is_none()
                &&& final(self).held() <= old(self).bounds().max_message
                &&& n <= old(input).len() && final(input)@.skip(n as int) == old(input)@.skip(n as int)
                &&& event.is_none() ==> n == old(input).len()
                &&& event.is_some() ==> n > 0 && event.unwrap().bounded(old(self).bounds().max_message)
                &&& event.is_some() ==> stream::run(old(self).state(),old(input)@.take(n-1)).out.len() == 0
                &&& event.is_some() && event.unwrap() is Message ==> final(self).idle()
                &&& event.is_some() && event.unwrap() is Close ==> final(self).stopped()
            })
    ))]
    pub fn decode(&mut self, input: &mut [u8]) -> Result<(usize, Option<Event>), ProtocolError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        if let Some((used, payload)) = self.short_binary(input) {
            return Ok((used, Some(Event::Message(Message::Binary(payload)))));
        }
        self.advance(input)
    }

    /// Commit consumption before the session can suspend again.
    #[cfg_attr(verus_only, verus_spec(r =>
        requires *old(start) <= old(input).len(), old(self).failed().is_some() || old(self).wf(),
        ensures final(self).bounds() == old(self).bounds(),
            r.is_err() ==> final(self).failed() == Some(r.unwrap_err()) && *final(start) == *old(start),
            r.is_ok() ==> ({
                let end = *final(start) as int;
                &&& old(self).failed().is_none() && final(self).wf() && final(self).failed().is_none()
                &&& final(self).held() <= old(self).bounds().max_message
                &&& *old(start) <= end <= old(input).len()
                &&& final(input)@.skip(end) == old(input)@.skip(end)
                &&& stream::run(old(self).state(), old(input)@.subrange(*old(start) as int,end))
                    == stream::observe(final(self).state(),r.unwrap())
                &&& r.unwrap().is_none() ==> end == old(input).len()
                &&& r.unwrap().is_some() ==> end > *old(start) && r.unwrap().unwrap().bounded(old(self).bounds().max_message)
                &&& r.unwrap().is_some() && r.unwrap().unwrap() is Message ==> final(self).idle()
            })
    ))]
    pub(crate) fn buffered(
        &mut self,
        input: &mut [u8],
        start: &mut usize,
    ) -> Result<Option<Event>, ProtocolError> {
        let (used, event) = self.decode(&mut input[*start..])?;
        *start += used;
        #[cfg(verus_only)]
        proof! {
            assert(old(input)@.skip(*old(start) as int).take(used as int) =~= old(input)@.subrange(*old(start) as int,*start as int));
            let i = *old(start) as int;
            assert(input@.skip(i).skip(used as int) =~= old(input)@.skip(i).skip(used as int));
            assert(input@.skip(*start as int) =~= input@.skip(i).skip(used as int));
            assert(old(input)@.skip(*start as int) =~= old(input)@.skip(i).skip(used as int));
        }
        Ok(event)
    }

    #[cfg_attr(verus_only, verus_spec(failed => ensures failed == self.failed().is_some()))]
    pub(crate) fn has_failed(&self) -> bool {
        self.failure.is_some()
    }

    /// Only an admitted data frame can justify a read past the ordinary window.
    #[cfg_attr(verus_only, verus_spec(n => requires self.wf(), ensures
        n > 0 ==> self.state().frame.is_some()
            && !(self.state().frame.unwrap().opcode is Close || self.state().frame.unwrap().opcode is Ping
                || self.state().frame.unwrap().opcode is Pong)
            && n == self.state().frame.unwrap().length - self.state().frame.unwrap().received,
    ))]
    pub(crate) fn frame_left(&self) -> usize {
        match &self.frame {
            Some(frame) if !frame.opcode.is_control() => frame.length - frame.received,
            _ => 0,
        }
    }

    /// Stored payload of the unfinished message.
    #[cfg_attr(verus_only, verus_spec(r => requires self.wf(), ensures r == self.held()))]
    pub(crate) fn gathered(&self) -> usize {
        if self.partial.is_none() {
            return 0;
        }
        match &self.frame {
            Some(frame) if !frame.opcode.is_control() => {
                self.size - (frame.length - frame.received)
            }
            _ => self.size,
        }
    }

    /// Whether the input so far ends between messages. EOF elsewhere truncates.
    #[cfg_attr(verus_only, verus_spec(r => ensures r == self.idle()))]
    pub fn is_idle(&self) -> bool {
        self.filled == 0 && self.frame.is_none() && self.partial.is_none()
    }

    #[cfg_attr(verus_only, verus_spec(r => requires old(self).wf(), old(self).frame.is_none(),
        ensures final(self).limits == old(self).limits, final(self).failure == old(self).failure,
            final(self).closed == old(self).closed,
            !old(self).closed ==> match r {
                Ok(n) => stream::run(old(self).state(),input@.take(n as int)) == stream::settle(final(self).state()) &&
                    (n > 0 ==> stream::run(old(self).state(),input@.take(n-1)).out.len() == 0),
                Err(e) => stream::run(old(self).state(),input@) == stream::bad(e),
            },
            r.is_ok() ==> final(self).charged() && r.unwrap() <= input.len() &&
                (if final(self).frame.is_none() { r.unwrap() == input.len() } else { r.unwrap() > 0 }),
            old(self).message_input(input@) ==> ({
                let f = final(self).frame.unwrap();
                let role = old(self).role;
                &&& r.is_ok() && r.unwrap() == rules::end(input@, role)
                &&& final(self).frame.is_some() && f.received == 0 && f.fin && f.length + r.unwrap() == input.len()
                &&& f.key.is_some() == (role == Role::Server)
                &&& f.key.is_some() ==> f.key.unwrap()@ == rules::key_bytes(input@, role)
                &&& match final(self).partial {
                    Some(Partial::Text(s,u)) => input@[0] == 129 && f.opcode == Opcode::Text && u.held(&s).len() == 0,
                    Some(Partial::Binary(b)) => input@[0] == 130 && f.opcode == Opcode::Binary && b@.len() == 0,
                    None => false,
                }
            })
    ))]
    fn prepare(&mut self, input: &[u8]) -> Result<usize, ProtocolError> {
        #[cfg(verus_only)]
        proof! {
            if !self.closed { stream::read(self.state(),input@); }
            reveal(stream::prepared);
        }
        let (n, frame) = rules::read_header(
            input,
            &mut self.header,
            &mut self.filled,
            self.role,
            self.partial.is_some(),
            &mut self.size,
            (self.limits.max_frame, self.limits.max_message),
        )?;
        if let Some(frame) = frame {
            match frame.opcode {
                Opcode::Text => {
                    self.partial = Some(Partial::Text(String::new(), Utf8::new()));
                }
                Opcode::Binary => self.partial = Some(Partial::Binary(Vec::new())),
                Opcode::Continuation => {}
                _ => self.control.clear(),
            }
            self.frame = Some(frame);
        }
        #[cfg(verus_only)]
        proof! {
            if let Some((_,b)) = self.state().data {
                if b.len() == 0 { assert(b =~= seq![]); }
            }
            if self.control@.len() == 0 { assert(self.control@ =~= seq![]); }
            assert(self.state() == stream::prepared(old(self).state(),old(self).state().h + input@.take(n as int),self.frame));
        }
        Ok(n)
    }

    // Leave resumable frame state to the paths that may need more bytes.
    #[inline]
    #[cfg_attr(verus_only, verus_spec(r => requires old(self).wf(), ensures
        final(self).limits == old(self).limits, final(self).failure == old(self).failure,
        final(self).closed == old(self).closed,
        r.is_none() ==> *final(self) == *old(self),
        r.is_some() ==> ({
            let (n,b) = r.unwrap();
            let e = Event::Message(Message::Binary(b));
            &&& !old(self).closed && final(self).wf() && final(self).idle()
            &&& 0 < n <= input.len() && e.bounded(old(self).limits.max_message)
            &&& stream::run(old(self).state(),input@.take(n as int)) == stream::observe(final(self).state(),Some(e))
            &&& stream::run(old(self).state(),input@.take(n-1)).out.len() == 0
            &&& old(self).message_input(input@) ==> delivered(Ok((n,Some(e))),input@,old(self).role)
        }),
    ))]
    fn short_binary(&mut self, input: &[u8]) -> Option<(usize, Vec<u8>)> {
        if input.len() < 6 || input[0] != 0x82 || self.closed || !self.is_idle() {
            return None;
        }
        let (_, length, key) = rules::short_masked(
            input,
            self.role,
            (self.limits.max_frame, self.limits.max_message),
        )?;
        if length > input.len() - 6 {
            return None;
        }
        let n = 6 + length;
        let mut payload = Vec::new();
        extend_masked(&mut payload, key, &input[6..n]);
        self.size = length;
        #[cfg(verus_only)]
        proof! {
            let w = input@;
            let before = old(self).state();
            assert(before.h =~= seq![]);
            assert(payload@ =~= mask::masked(w.subrange(6,n as int),key,0));
            let f = Frame { fin: true, opcode: Opcode::Binary, length, received: 0, key: Some(key) };
            assert(stream::plain(f,w.subrange(6,n as int)) =~= payload@);
            stream::short_binary(before,w,length,key,payload@);
            assert(self.state() == (stream::State { size: length, ..before }));
            if old(self).message_input(w) {
                reveal(rules::ready);
                assert(rules::end(w,self.role) == 6);
                assert(w.skip(6) =~= w.subrange(6,n as int));
                assert(payload@ =~= plain(w,self.role));
            }
        }
        Some((n, payload))
    }

    // Do not make a complete short binary frame pay for the streaming decoder's stack.
    #[inline(never)]
    #[cfg_attr(verus_only, verus_spec(r => requires old(self).wf(),
        ensures final(self).limits == old(self).limits,
            r.is_ok() ==> final(self).failure == old(self).failure,
            r.is_err() ==> final(self).failure == Some(r.unwrap_err()),
            match r {
                Ok((n,e)) => stream::run(old(self).state(),old(input)@.take(n as int)) == stream::observe(final(self).state(),e),
                Err(e) => stream::run(old(self).state(),old(input)@) == stream::bad(e),
            },
            old(self).closed ==> r == Ok((old(input).len(), None::<Event>)) && final(self).closed,
            old(self).message_input(old(input)@) ==> delivered(r, old(input)@, old(self).side()),
            r.is_ok() ==> ({
                let (n, event) = r.unwrap();
                &&& final(self).wf() && n <= old(input).len()
                &&& final(input)@.skip(n as int) == old(input)@.skip(n as int)
                &&& event.is_none() ==> n == old(input).len()
                &&& event.is_some() ==> n > 0 && event.unwrap().bounded(old(self).limits.max_message)
                &&& event.is_some() ==> stream::run(old(self).state(),old(input)@.take(n-1)).out.len() == 0
                &&& event.is_some() && event.unwrap() is Message ==> final(self).idle()
                &&& event.is_some() && event.unwrap() is Close ==> final(self).closed
            })
    ))]
    fn advance(&mut self, input: &mut [u8]) -> Result<(usize, Option<Event>), ProtocolError> {
        #[cfg(verus_only)]
        proof_decl! { let ghost w = input@; let ghost peer = self.role; let ghost single = self.message_input(w); }
        #[cfg(verus_only)]
        proof! { reveal(stream::run); }
        let mut used = 0;
        #[cfg_attr(verus_only, verus_spec(
            invariant self.wf(), self.limits == old(self).limits, self.failure == old(self).failure,
                self.closed == old(self).closed, used <= input.len() == old(input).len(),
                w == old(input)@, peer == old(self).role, single == old(self).message_input(w),
                single ==> used == 0 && *self == *old(self) && input@ == w,
                stream::run(old(self).state(), w.take(used as int)) == stream::quiet(self.state()),
                input@.skip(used as int) == w.skip(used as int),
            decreases input.len() - used,
        ))]
        loop {
            #[cfg(verus_only)]
            proof_decl! { let ghost start = old(self).state(); let ghost prev = self.state(); let ghost pos = used as int; }
            #[cfg(verus_only)]
            proof! {
                reveal(stream::settle);
                assert(input@.skip(pos) =~= w.skip(pos));
                stream::follow(start,w,pos,prev,w.len()-pos);
                assert(w.take(w.len() as int) =~= w);
                assert(w.skip(pos).take(w.len()-pos) =~= w.skip(pos));
            }
            if self.closed {
                #[cfg(verus_only)]
                proof! { stream::silent(prev,w.skip(pos)); }
                return Ok((input.len(), None));
            }
            if self.frame.is_none() {
                #[cfg(verus_only)]
                proof! { if single { assert(input@.skip(used as int) =~= w); } }
                match self.prepare(&input[used..]) {
                    Ok(n) => used += n,
                    Err(error) => {
                        self.failure = Some(error);
                        return Err(error);
                    }
                }
                #[cfg(verus_only)]
                proof! {
                    stream::follow(start,w,pos,prev,used-pos);
                    if used > pos { stream::follow(start,w,pos,prev,used-pos-1); }
                }
                if self.frame.is_none() {
                    return Ok((used, None));
                }
            }
            #[cfg(verus_only)]
            proof_decl! { let ghost s = self.state(); let ghost i = used as int; }
            #[cfg(verus_only)]
            proof! { assert(stream::run(start,w.take(i)) == stream::settle(s)); }
            // The payload may be empty, so do not wait for another byte.
            #[cfg(verus_only)]
            proof_decl! { let ghost offered = input@; }
            let result = self.payload(input, &mut used);
            #[cfg(verus_only)]
            proof! {
                stream::link(start,w,i,used as int,s);
                let bytes = w.subrange(i,used as int);
                assert forall|j:int| pos <= j < w.len() implies #[trigger] offered[j] == w[j] by {
                    assert(offered.skip(pos)[j-pos] == w.skip(pos)[j-pos]);
                }
                assert(offered.subrange(i,used as int) =~= bytes);
                assert(stream::window(s,bytes) == match result {
                    Ok(e) => stream::observe(self.state(),e), Err(e) => stream::bad(e),
                });
                assert(offered.skip(used as int) =~= w.skip(used as int));
                if single {
                    assert(used == w.len());
                    assert(s.data.unwrap().1 =~= seq![]);
                    assert(stream::key(s.frame.unwrap())@ =~= rules::key_bytes(w,peer));
                    assert(bytes =~= w.skip(rules::end(w,peer)));
                    assert(stream::plain(s.frame.unwrap(),bytes) =~= plain(w,peer));
                    stream::final_data(s,bytes,plain(w,peer),w[0] == 129);
                    assert(stream::window(s,bytes).out.len() == 1);
                    assert(result.is_ok() && result.unwrap().is_some());
                    assert(stream::window(s,bytes).out[0] == stream::item(result.unwrap().unwrap()));
                    assert(stream::item(result.unwrap().unwrap()) == stream::Item::Data(w[0] == 129,plain(w,peer)));
                }
            }
            let event = match result {
                Ok(event) => event,
                Err(error) => {
                    self.failure = Some(error);
                    return Err(error);
                }
            };
            if self.frame.is_some() || event.is_some() {
                return Ok((used, event));
            }
        }
    }

    #[cfg_attr(verus_only, verus_spec(r =>
        requires old(self).charged(), old(self).frame.is_some(), !old(self).closed, *old(used) <= old(input).len(),
        ensures final(self).limits == old(self).limits, final(self).failure == old(self).failure,
            *old(used) <= *final(used) <= old(input).len() == final(input).len(),
            ({
                let f = old(self).frame.unwrap();
                let n = f.received + *final(used) - *old(used);
                &&& n <= f.length && (n == f.length || *final(used) == old(input).len())
                &&& r.is_ok() ==> final(self).frame.is_some() == (n < f.length)
            }),
            stream::window(old(self).state(),old(input)@.subrange(*old(used) as int,*final(used) as int)) == match r {
                Ok(e) => stream::observe(final(self).state(),e), Err(e) => stream::bad(e),
            },
            r.is_ok() ==> final(self).wf() && final(input)@.skip(*final(used) as int) == old(input)@.skip(*final(used) as int),
            r.is_ok() && r.unwrap().is_none() ==> !final(self).closed,
            r.is_ok() && r.unwrap().is_some() && r.unwrap().unwrap() is Message ==> final(self).idle(),
            r.is_ok() && r.unwrap().is_some() ==> final(self).frame.is_none() &&
                r.unwrap().unwrap().bounded(old(self).limits.max_message) && (r.unwrap().unwrap() is Close ==> final(self).closed)
    ))]
    fn payload(
        &mut self,
        input: &mut [u8],
        used: &mut usize,
    ) -> Result<Option<Event>, ProtocolError> {
        #[cfg(verus_only)]
        proof_decl! { let ghost s = self.state(); }
        let Some(frame) = &mut self.frame else {
            return Err(ProtocolError::UnexpectedContinuation);
        };
        let key = turned(frame.key.unwrap_or([0; 4]), frame.received);
        let count = rules::consume(&mut frame.received, frame.length, used, input.len());
        let bytes = &mut input[*used - count..*used];
        #[cfg(verus_only)]
        proof_decl! { let ghost raw = bytes@; let ghost b = mask::masked(raw,key,0); }
        #[cfg(verus_only)]
        proof! {
            reveal(stream::window); reveal(stream::settle);
            assert(raw == old(input)@.subrange(*old(used) as int,*used as int));
            assert(b =~= stream::plain(s.frame.unwrap(),raw));
            if count == 0 {
                if let Some((_,data)) = s.data { assert(data+b =~= data); }
                assert(s.ctrl+b =~= s.ctrl);
                assert(stream::appended(s,b) == s);
            }
        }
        let done = frame.received == frame.length;
        let (fin, opcode) = (frame.fin, frame.opcode);
        if opcode.is_control() {
            extend_masked(&mut self.control, key, bytes);
        } else {
            match &mut self.partial {
                Some(partial) => partial.append(key, bytes)?,
                None => return Err(ProtocolError::UnexpectedContinuation),
            }
        }
        #[cfg(verus_only)]
        proof! {
            assert(input@.skip(*used as int) =~= old(input)@.skip(*used as int));
            assert(stream::accepts(s,b));
            assert(self.state() == stream::appended(s,b));
            assert(stream::window(s,raw) == stream::settle(self.state()));
        }
        if !done {
            return Ok(None);
        }
        self.frame = None;
        self.filled = 0;
        #[cfg(verus_only)]
        proof! {
            assert(self.wf());
            assert(self.state().h =~= seq![]);
            assert(stream::window(s,raw) == stream::finish(self.state(),fin,opcode));
        }
        self.finish(fin, opcode)
    }

    #[cfg_attr(verus_only, verus_spec(r => requires old(self).wf(), old(self).frame.is_none(), !old(self).closed,
        ensures final(self).limits == old(self).limits, final(self).failure == old(self).failure,
            stream::finish(old(self).state(),fin,opcode) == match r {
                Ok(e) => stream::observe(final(self).state(),e), Err(e) => stream::bad(e),
            },
            r.is_ok() ==> final(self).wf() && final(self).frame.is_none() && final(self).closed == (opcode == Opcode::Close),
            final(self).filled == old(self).filled,
            r.is_ok() && r.unwrap().is_some() && r.unwrap().unwrap() is Message ==> final(self).partial.is_none(),
            r.is_ok() && r.unwrap().is_some() ==> r.unwrap().unwrap().bounded(old(self).limits.max_message) &&
                ((r.unwrap().unwrap() is Close) == (opcode == Opcode::Close)),
            r.is_ok() && opcode == Opcode::Close ==> r.unwrap().is_some(),
            fin && (opcode == Opcode::Binary || opcode == Opcode::Text || opcode == Opcode::Continuation) ==> match old(self).partial {
                Some(Partial::Binary(b)) => r == Ok(Some(Event::Message(Message::Binary(b)))),
                Some(Partial::Text(s, u)) => if u.pending().len() == 0 { r == Ok(Some(Event::Message(Message::Text(s)))) }
                    else { r == Err::<Option<Event>, ProtocolError>(ProtocolError::InvalidUtf8) },
                None => true,
            }
    ))]
    fn finish(&mut self, fin: bool, opcode: Opcode) -> Result<Option<Event>, ProtocolError> {
        #[cfg(verus_only)]
        proof! {
            reveal(stream::finish);
            if let Some(Partial::Text(s,u)) = &self.partial {
                crate::text::joined(s@,u.pending());
                crate::text::classify(u.held(s));
                if u.pending().len() == 0 { assert(u.held(s) =~= encode_utf8(s@)); }
            }
        }
        Ok(match opcode {
            Opcode::Ping | Opcode::Pong => {
                let mut data = Vec::new();
                std::mem::swap(&mut self.control, &mut data);
                #[cfg(verus_only)]
                proof! { assert(self.control@ =~= seq![]); }
                if matches!(opcode, Opcode::Ping) {
                    Some(Event::Ping(data))
                } else {
                    Some(Event::Pong(data))
                }
            }
            Opcode::Close => {
                let status = parse_close(&self.control)?;
                self.closed = true;
                self.partial = None;
                Some(Event::Close(status))
            }
            _ if !fin => None,
            _ => match self.partial.take() {
                Some(Partial::Text(_, state)) if !state.is_complete() => {
                    return Err(ProtocolError::InvalidUtf8);
                }
                Some(Partial::Text(text, _)) => Some(Event::Message(Message::Text(text))),
                Some(Partial::Binary(data)) => Some(Event::Message(Message::Binary(data))),
                None => None,
            },
        })
    }
}

#[cfg_attr(verus_only, verus_spec(r => requires payload.len() <= 125, ensures
    stream::close(payload@) == match r {
        Err(e) => Err(e), Ok(None) => Ok(None), Ok(Some(c)) => Ok(Some((c.status().wire(),c.bytes()))),
    },
    r.is_ok() == (payload.len() == 0 || (payload.len() >= 2 && ({
        let n = payload@[0] * 256 + payload@[1];
        (1000 <= n <= 1003 || 1007 <= n <= 1014 || 3000 <= n <= 4999) && valid_utf8(payload@.skip(2))
    }))),
    r.is_ok() && payload.len() >= 2 ==> r.unwrap().is_some() &&
        r.unwrap().unwrap().status().wire() == payload@[0] * 256 + payload@[1] &&
        r.unwrap().unwrap().bytes() == payload@.skip(2)
))]
fn parse_close(payload: &[u8]) -> Result<Option<CloseFrame>, ProtocolError> {
    #[cfg(verus_only)]
    proof! { reveal(stream::close); }
    let Some((known, reason)) = rules::close_prefix(payload)? else {
        return Ok(None);
    };
    let Ok(reason) = std::str::from_utf8(reason) else {
        return Err(ProtocolError::InvalidUtf8);
    };
    match CloseFrame::from_string(known, reason.to_owned()) {
        Ok(status) => Ok(Some(status)),
        Err(_) => Err(ProtocolError::ControlTooLong),
    }
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::FragmentedControl => "control frames cannot be fragmented",
            Self::ControlTooLong => "control payload too long",
            Self::UnexpectedContinuation => "no message to continue",
            Self::UnfinishedMessage => "previous message is unfinished",
            Self::MaskMismatch => "masking key does not match the role",
            Self::Closed => "close frame already written",
        })
    }
}
impl std::error::Error for EncodeError {}

#[cfg(verus_only)]
verus! {
    pub open spec fn head(fin: bool, op: Opcode, n: u64, key: Option<[u8; 4]>) -> Seq<u8> {
        let first = (if fin { 128u8 } else { 0u8 }) | match op {
            Opcode::Continuation => 0u8, Opcode::Text => 1u8, Opcode::Binary => 2u8,
            Opcode::Close => 8u8, Opcode::Ping => 9u8, Opcode::Pong => 10u8,
        };
        let m = if key.is_some() { 128u8 } else { 0u8 };
        let h = if n < 126 { seq![first, m | n as u8] }
            else if n <= 65535 { seq![first, m | 126u8, (n >> 8) as u8, n as u8] }
            else { seq![first, m | 127u8, (n >> 56) as u8, (n >> 48) as u8,
                (n >> 40) as u8, (n >> 32) as u8, (n >> 24) as u8, (n >> 16) as u8,
                (n >> 8) as u8, n as u8] };
        match key { Some(k) => h + k@, None => h }
    }
    pub open spec fn wire(fin: bool, op: Opcode, b: Seq<u8>, key: Option<[u8; 4]>) -> Seq<u8> {
        head(fin, op, b.len() as u64, key) + match key {
            Some(k) => mask::masked(b, k, 0), None => b,
        }
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl Encoder {
    /// Append one frame to `out`. A client must pass a fresh unpredictable key
    /// for each frame.
    #[cfg_attr(verus_only, verus_spec(r => requires payload.len() <= usize::MAX - 14,
        ensures ({
            let control = opcode == Opcode::Close || opcode == Opcode::Ping || opcode == Opcode::Pong;
            &&& final(self).side() == old(self).side()
            &&& r.is_ok() == (!old(self).stopped() && key.is_some() == (old(self).side() == Role::Client) &&
                (if control { fin && payload.len() <= 125 } else { (opcode == Opcode::Continuation) == old(self).fragmented() }))
            &&& r.is_err() ==> *final(self) == *old(self) && final(out)@ == old(out)@
            &&& r.is_ok() ==> final(self).stopped() == (opcode == Opcode::Close)
            &&& r.is_ok() ==> final(self).fragmented() == (if control { old(self).fragmented() } else { !fin })
            &&& r.is_ok() ==> final(out)@ == old(out)@ + wire(fin, opcode, payload@, key)
        })
    ))]
    pub fn encode(
        &mut self,
        fin: bool,
        opcode: Opcode,
        payload: &[u8],
        key: Option<[u8; 4]>,
        out: &mut Vec<u8>,
    ) -> Result<(), EncodeError> {
        let first = self.begin(fin, opcode, payload.len(), key.is_some())?;
        out.reserve(payload.len() + 14);
        out.push(first);
        let mask = if key.is_some() { 0x80 } else { 0 };
        let length = payload.len();
        if length < 126 {
            out.push(mask | length as u8);
        } else if length <= u16::MAX as usize {
            out.push(mask | 126);
            let n = length as u64;
            out.extend_from_slice(&[(n >> 8) as u8, n as u8]);
        } else {
            out.push(mask | 127);
            let n = length as u64;
            out.extend_from_slice(&[
                (n >> 56) as u8,
                (n >> 48) as u8,
                (n >> 40) as u8,
                (n >> 32) as u8,
                (n >> 24) as u8,
                (n >> 16) as u8,
                (n >> 8) as u8,
                n as u8,
            ]);
        }
        if let Some(key) = key {
            out.extend_from_slice(&key);
        }
        #[cfg(verus_only)]
        proof! { assert(out@ =~= old(out)@ + head(fin, opcode, length as u64, key)); }
        match key {
            Some(key) => extend_masked(out, key, payload),
            None => out.extend_from_slice(payload),
        }
        #[cfg(verus_only)]
        proof! { assert(out@ =~= old(out)@ + wire(fin, opcode, payload@, key)); }
        Ok(())
    }
}
