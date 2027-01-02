//! Frame admission, before payload allocation.
#[cfg(verus_only)]
use crate::wire_lemma as spec;
#[cfg(verus_only)]
use vstd::prelude::*;

/// The largest payload of a control frame.
#[cfg_attr(verus_only, verus_verify)]
pub const MAX_CONTROL_PAYLOAD: usize = 125;

/// The local side of a connection. Clients mask what they send.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Sends masked frames and accepts only unmasked ones.
    Client,
    /// Sends unmasked frames and accepts only masked ones.
    Server,
}

/// The kind of a frame.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Opcode {
    Continuation,
    Text,
    Binary,
    Close,
    Ping,
    Pong,
}

#[cfg_attr(verus_only, verus_verify)]
impl Opcode {
    #[cfg_attr(verus_only, verus_spec(r => ensures r == match self {
        Self::Continuation => 0u8, Self::Text => 1u8, Self::Binary => 2u8,
        Self::Close => 8u8, Self::Ping => 9u8, Self::Pong => 10u8,
    }, no_unwind))]
    pub(super) fn bits(self) -> u8 {
        match self {
            Self::Continuation => 0x0,
            Self::Text => 0x1,
            Self::Binary => 0x2,
            Self::Close => 0x8,
            Self::Ping => 0x9,
            Self::Pong => 0xa,
        }
    }

    /// Whether this is a close, ping or pong.
    #[cfg_attr(verus_only, verus_spec(r => ensures r == (self == Self::Close || self == Self::Ping || self == Self::Pong), no_unwind))]
    pub fn is_control(self) -> bool {
        matches!(self, Self::Close | Self::Ping | Self::Pong)
    }
}

/// A close status code that may appear on the wire.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CloseCode(u16);

#[cfg(verus_only)]
verus! {
impl CloseCode {
    pub closed spec fn wire(self) -> u16 { self.0 }
}
}

#[cfg(verus_only)]
verus! {
impl ProtocolError {
    pub open spec fn refusal(self) -> u16 {
        match self {
            Self::FrameTooBig | Self::MessageTooBig => 1009,
            Self::InvalidUtf8 => 1007,
            _ => 1002,
        }
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl ProtocolError {
    /// The status to send when failing the connection.
    #[cfg_attr(verus_only, verus_spec(r => ensures r.wire() == self.refusal()))]
    pub fn close_code(self) -> CloseCode {
        match self {
            Self::FrameTooBig | Self::MessageTooBig => CloseCode(1009),
            Self::InvalidUtf8 => CloseCode(1007),
            _ => CloseCode(1002),
        }
    }
}

impl CloseCode {
    /// The purpose of the connection is fulfilled.
    pub const NORMAL: Self = Self(1000);
    /// The endpoint goes away, for example a server that shuts down.
    pub const GOING_AWAY: Self = Self(1001);
    /// A violation of the protocol.
    pub const PROTOCOL: Self = Self(1002);
    /// A kind of data that the endpoint cannot accept.
    pub const UNSUPPORTED: Self = Self(1003);
    /// Data that does not match its type, such as text that is not UTF-8.
    pub const INVALID_DATA: Self = Self(1007);
    /// A violation of the policy of the endpoint.
    pub const POLICY: Self = Self(1008);
    /// A message beyond the limit of the endpoint.
    pub const TOO_BIG: Self = Self(1009);
    /// The server hit an unexpected condition.
    pub const INTERNAL: Self = Self(1011);
}

#[cfg_attr(verus_only, verus_verify)]
impl CloseCode {
    /// Accept registered codes (1000 to 1003 and 1007 to 1014) and the ranges
    /// for libraries and applications (3000 to 4999). Codes that only report a
    /// local condition, such as 1005 and 1006, are refused.
    #[cfg_attr(verus_only, verus_spec(r => ensures
        r.is_some() == (1000 <= code <= 1003 || 1007 <= code <= 1014 || 3000 <= code <= 4999),
        r.is_some() ==> r.unwrap().wire() == code,
        no_unwind
    ))]
    pub fn new(code: u16) -> Option<Self> {
        if matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999) {
            Some(Self(code))
        } else {
            None
        }
    }

    /// The number on the wire.
    #[cfg_attr(verus_only, verus_spec(r => ensures r == self.wire()))]
    pub fn get(self) -> u16 {
        self.0
    }
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    (r == Ok(None::<(CloseCode, &[u8])>)) == (payload.len() == 0),
    payload.len() == 1 ==> r == Err::<Option<(CloseCode, &[u8])>, ProtocolError>(ProtocolError::TruncatedCloseCode),
    payload.len() >= 2 ==> ({
        let n = payload@[0] * 256 + payload@[1];
        &&& r.is_ok() == (1000 <= n <= 1003 || 1007 <= n <= 1014 || 3000 <= n <= 4999)
        &&& r.is_ok() ==> r.unwrap().is_some() && r.unwrap().unwrap().0.wire() == n &&
            r.unwrap().unwrap().1@ == payload@.skip(2)
        &&& r.is_err() ==> r.unwrap_err() == ProtocolError::InvalidCloseCode(n as u16)
    }),
    no_unwind
))]
#[expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "close_prefix proves the two-byte code path does not unwind"
)]
pub(super) fn close_prefix(payload: &[u8]) -> Result<Option<(CloseCode, &[u8])>, ProtocolError> {
    if payload.is_empty() {
        return Ok(None);
    }
    if payload.len() == 1 {
        return Err(ProtocolError::TruncatedCloseCode);
    }
    let code = payload[0] as u16 * 256 + payload[1] as u16;
    match CloseCode::new(code) {
        Some(known) => Ok(Some((known, payload.split_at(2).1))),
        None => Err(ProtocolError::InvalidCloseCode(code)),
    }
}

/// A frame that must not be sent. Nothing was written.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EncodeError {
    /// A control frame must not be fragmented.
    FragmentedControl,
    /// A control payload exceeds 125 bytes, or a close reason 123.
    ControlTooLong,
    /// A continuation without a message to continue.
    UnexpectedContinuation,
    /// A new message before the previous one was finished.
    UnfinishedMessage,
    /// Clients need a masking key and servers must not use one.
    MaskMismatch,
    /// A close frame was already written.
    Closed,
}

/// Writes frames and tracks fragmentation.
///
/// Text content is not checked here, since a fragment may end inside a
/// character. The [`Payload`](crate::Payload) type ensures it for messages.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug)]
pub struct Encoder {
    role: Role,
    open: bool,
    closed: bool,
}

#[cfg(verus_only)]
verus! {
impl Encoder {
    pub closed spec fn side(&self) -> Role { self.role }
    pub closed spec fn fragmented(&self) -> bool { self.open }
    pub closed spec fn stopped(&self) -> bool { self.closed }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl Encoder {
    /// `role` is the local side.
    #[cfg_attr(verus_only, verus_spec(r => ensures r.side() == role, !r.fragmented(), !r.stopped()))]
    pub fn new(role: Role) -> Self {
        Self {
            role,
            open: false,
            closed: false,
        }
    }

    #[cfg_attr(verus_only, verus_spec(r =>
        ensures ({
            let control = opcode == Opcode::Close || opcode == Opcode::Ping || opcode == Opcode::Pong;
            &&& final(self).side() == old(self).side()
            &&& r.is_ok() == (!old(self).stopped() && masked == (old(self).side() == Role::Client) &&
                (if control { fin && length <= 125 } else { (opcode == Opcode::Continuation) == old(self).fragmented() }))
            &&& r.is_err() ==> *final(self) == *old(self)
            &&& r.is_ok() ==> final(self).stopped() == (opcode == Opcode::Close)
            &&& r.is_ok() ==> final(self).fragmented() == (if control { old(self).fragmented() } else { !fin })
            &&& r.is_ok() ==> r.unwrap() == ((if fin { 128u8 } else { 0u8 }) | match opcode {
                Opcode::Continuation => 0u8, Opcode::Text => 1u8, Opcode::Binary => 2u8,
                Opcode::Close => 8u8, Opcode::Ping => 9u8, Opcode::Pong => 10u8,
            })
        }),
        no_unwind
    ))]
    pub(super) fn begin(
        &mut self,
        fin: bool,
        opcode: Opcode,
        length: usize,
        masked: bool,
    ) -> Result<u8, EncodeError> {
        if self.closed {
            return Err(EncodeError::Closed);
        }
        if masked != matches!(self.role, Role::Client) {
            return Err(EncodeError::MaskMismatch);
        }
        if opcode.is_control() {
            if !fin {
                return Err(EncodeError::FragmentedControl);
            }
            if length > MAX_CONTROL_PAYLOAD {
                return Err(EncodeError::ControlTooLong);
            }
            self.closed = matches!(opcode, Opcode::Close);
        } else {
            match (matches!(opcode, Opcode::Continuation), self.open) {
                (true, false) => return Err(EncodeError::UnexpectedContinuation),
                (false, true) => return Err(EncodeError::UnfinishedMessage),
                _ => self.open = !fin,
            }
        }
        Ok(if fin { 0x80 } else { 0 } | opcode.bits())
    }
}

/// Input that violates the protocol or a limit. The connection must fail.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProtocolError {
    /// A reserved bit is set, but no extension was negotiated.
    ReservedBits,
    /// The opcode is reserved.
    UnknownOpcode(u8),
    /// A control frame is fragmented.
    FragmentedControl,
    /// The payload of a control frame exceeds 125 bytes.
    ControlTooLong,
    /// A client sent an unmasked frame.
    Unmasked,
    /// A server sent a masked frame.
    Masked,
    /// The length does not use the shortest form.
    NonMinimalLength,
    /// The most significant bit of a 64-bit length is set.
    LengthOverflow,
    /// A continuation without a message to continue.
    UnexpectedContinuation,
    /// A new message before the previous one was finished.
    UnfinishedMessage,
    /// A frame exceeds [`super::Limits::max_frame`].
    FrameTooBig,
    /// A message exceeds [`super::Limits::max_message`].
    MessageTooBig,
    /// Text or a close reason is not UTF-8.
    InvalidUtf8,
    /// A close payload of a single byte.
    TruncatedCloseCode,
    /// A close code that must not appear on the wire.
    InvalidCloseCode(u16),
}

#[cfg_attr(verus_only, verus_spec(r => ensures ({
    let code = first & 15u8;
    let fin = first & 128u8 != 0;
    &&& r.is_err() ==> spec::first_error(first, open) == Some(r.unwrap_err())
    &&& r.is_ok() ==> spec::first_error(first, open).is_none()
    &&& r.is_ok() == (first & 112u8 == 0 &&
        ((code == 0 && open) || ((code == 1 || code == 2) && !open) ||
         ((code == 8 || code == 9 || code == 10) && fin)))
    &&& r.is_ok() ==> r.unwrap().0 == fin && r.unwrap().1 == match code {
        0 => Opcode::Continuation, 1 => Opcode::Text, 2 => Opcode::Binary,
        8 => Opcode::Close, 9 => Opcode::Ping, _ => Opcode::Pong,
    }
}), no_unwind))]
pub(super) fn start(first: u8, open: bool) -> Result<(bool, Opcode), ProtocolError> {
    let fin = first & 0x80 != 0;
    if first & 0x70 != 0 {
        return Err(ProtocolError::ReservedBits);
    }
    let opcode = match first & 0x0f {
        0x0 => Opcode::Continuation,
        0x1 => Opcode::Text,
        0x2 => Opcode::Binary,
        0x8 => Opcode::Close,
        0x9 => Opcode::Ping,
        0xa => Opcode::Pong,
        bits => return Err(ProtocolError::UnknownOpcode(bits)),
    };
    match (opcode, open) {
        _ if opcode.is_control() && !fin => Err(ProtocolError::FragmentedControl),
        (Opcode::Continuation, false) => Err(ProtocolError::UnexpectedContinuation),
        (Opcode::Text | Opcode::Binary, true) => Err(ProtocolError::UnfinishedMessage),
        _ => Ok((fin, opcode)),
    }
}

#[cfg_attr(verus_only, verus_spec(r => ensures ({
    let n = second & 127u8;
    let control = opcode == Opcode::Close || opcode == Opcode::Ping || opcode == Opcode::Pong;
    &&& r.is_err() ==> spec::second_error(second, role, opcode) == Some(r.unwrap_err())
    &&& r.is_ok() ==> spec::second_error(second, role, opcode).is_none()
    &&& r.is_ok() == ((second & 128u8 != 0) == (role == Role::Server) && (!control || n <= 125))
    &&& r.is_ok() ==> r.unwrap().0 == (role == Role::Server) && r.unwrap().1 == n &&
        r.unwrap().2 == (if n == 126 { 4usize } else if n == 127 { 10 } else { 2 })
}), no_unwind))]
#[expect(
    clippy::arithmetic_side_effects,
    reason = "layout verifies that the extension has at most eight bytes"
)]
fn layout(second: u8, role: Role, opcode: Opcode) -> Result<(bool, u8, usize), ProtocolError> {
    let masked = second & 0x80 != 0;
    match (role, masked) {
        (Role::Server, false) => return Err(ProtocolError::Unmasked),
        (Role::Client, true) => return Err(ProtocolError::Masked),
        _ => {}
    }
    let short = second & 0x7f;
    if opcode.is_control() && short as usize > MAX_CONTROL_PAYLOAD {
        return Err(ProtocolError::ControlTooLong);
    }
    let extended = match short {
        126 => 2,
        127 => 8,
        _ => 0,
    };
    Ok((masked, short, 2 + extended))
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires before <= max_message,
    ensures ({
        let control = opcode == Opcode::Close || opcode == Opcode::Ping || opcode == Opcode::Pong;
        let total = if opcode == Opcode::Continuation { before + length } else { length as int };
        &&& r.is_err() ==> spec::length_error(short, length, opcode, before, (max_frame, max_message)) == Some(r.unwrap_err())
        &&& r.is_ok() ==> spec::length_error(short, length, opcode, before, (max_frame, max_message)).is_none()
        &&& r.is_ok() == (length < 9223372036854775808 && (short != 126 || length >= 126) &&
            (short != 127 || length >= 65536) && length <= usize::MAX &&
            (control || (length <= max_frame && total <= max_message)))
        &&& r.is_ok() ==> r.unwrap() == length
    }),
    no_unwind
))]
fn admit(
    short: u8,
    length: u64,
    opcode: Opcode,
    before: usize,
    max_frame: usize,
    max_message: usize,
) -> Result<usize, ProtocolError> {
    if length >= 0x8000_0000_0000_0000 {
        return Err(ProtocolError::LengthOverflow);
    }
    if (short == 126 && length < 126) || (short == 127 && length <= 0xffff) {
        return Err(ProtocolError::NonMinimalLength);
    }
    if length > usize::MAX as u64 {
        return Err(ProtocolError::FrameTooBig);
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "admit checks length <= usize::MAX before converting"
    )]
    let length = length as usize;
    if !opcode.is_control() {
        if length > max_frame {
            return Err(ProtocolError::FrameTooBig);
        }
        let used = match opcode {
            Opcode::Continuation => before,
            _ => 0,
        };
        if length > max_message.saturating_sub(used) {
            return Err(ProtocolError::MessageTooBig);
        }
    }
    Ok(length)
}

#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug)]
pub(crate) struct Frame {
    pub(crate) fin: bool,
    pub(crate) opcode: Opcode,
    pub(crate) key: Option<[u8; 4]>,
    pub(crate) length: usize,
    pub(crate) received: usize,
}

#[cfg_attr(verus_only, verus_spec(count =>
    requires *old(received) <= length, *old(used) <= available,
    ensures *final(received) == *old(received) + count, *final(received) <= length,
        *final(used) == *old(used) + count, *final(used) <= available,
        *final(received) == length || *final(used) == available,
    no_unwind
))]
#[expect(
    clippy::arithmetic_side_effects,
    reason = "consume proves both cursors stay within their original bounds"
)]
pub(super) fn consume(
    received: &mut usize,
    length: usize,
    used: &mut usize,
    available: usize,
) -> usize {
    let remaining = length - *received;
    let offered = available - *used;
    let count = if remaining < offered {
        remaining
    } else {
        offered
    };
    *received += count;
    *used += count;
    count
}

#[cfg(verus_only)]
verus! {
    pub open spec fn network(h: Seq<u8>, end: int) -> u64
        decreases end when end >= 2
    {
        if end <= 2 { 0 } else { (network(h, end - 1) << 8) | h[end - 1] as u64 }
    }
    pub open spec fn at(w: Seq<u8>) -> int {
        let s = w[1] & 127u8;
        if s == 126 { 4 } else if s == 127 { 10 } else { 2 }
    }
    pub open spec fn end(w: Seq<u8>, role: Role) -> int {
        at(w) + if role == Role::Server { 4int } else { 0int }
    }
    pub open spec fn length(w: Seq<u8>) -> u64 {
        if at(w) == 2 { (w[1] & 127u8) as u64 } else { network(w, at(w)) }
    }
    pub open spec fn data_prefix(w: Seq<u8>, n: int, role: Role, limits: (usize, usize)) -> bool {
        &&& w[0] == 129 || w[0] == 130
        &&& n >= 2 ==> ((w[1] & 128u8 != 0) == (role == Role::Server))
        &&& n >= at(w) ==> length(w) <= limits.0 && length(w) <= limits.1 && length(w) < 9223372036854775808 &&
            (at(w) != 4 || length(w) >= 126) && (at(w) != 10 || length(w) >= 65536)
    }
    #[verifier::opaque]
    pub open spec fn ready(w: Seq<u8>, role: Role, limits: (usize, usize)) -> bool {
        &&& w.len() >= 2
        &&& data_prefix(w, w.len() as int, role, limits)
        &&& w.len() == end(w, role) + length(w)
    }
    pub open spec fn key_bytes(w: Seq<u8>, role: Role) -> Seq<u8> {
        if role == Role::Server { w.subrange(at(w), at(w) + 4) } else { seq![0u8, 0, 0, 0] }
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires 1 <= filled <= 14, *old(size) <= max_message,
    ensures
        r == spec::decide(h@.take(filled as int), role, open, *old(size), (max_frame, max_message)),
        *final(size) == spec::charged(r, *old(size)),
        *final(size) <= max_message,
        !open && data_prefix(h@, filled as int, role, (max_frame, max_message)) ==> (
            r.is_ok() && (r.unwrap().is_some() == (filled >= end(h@, role)))) ,
        r == Ok(None::<Frame>) ==> filled < 14,
        r.is_err() || r == Ok(None::<Frame>) ==> *final(size) == *old(size),
        r.is_ok() && r.unwrap().is_some() ==> ({
            let f = r.unwrap().unwrap();
            let code = h@[0] & 15u8;
            let short = h@[1] & 127u8;
            let at = if short == 126 { 4int } else if short == 127 { 10int } else { 2int };
            let control = code == 8 || code == 9 || code == 10;
            &&& h@[0] & 112u8 == 0
            &&& f.fin == (h@[0] & 128u8 != 0)
            &&& (code == 0 && open) || ((code == 1 || code == 2) && !open) || (control && f.fin && short <= 125)
            &&& f.opcode == match code { 0 => Opcode::Continuation, 1 => Opcode::Text, 2 => Opcode::Binary,
                8 => Opcode::Close, 9 => Opcode::Ping, _ => Opcode::Pong }
            &&& (h@[1] & 128u8 != 0) == (role == Role::Server)
            &&& f.key.is_some() == (role == Role::Server)
            &&& filled >= at + (if f.key.is_some() { 4int } else { 0int })
            &&& f.key.is_some() ==> forall|i: int| 0 <= i < 4 ==> #[trigger] f.key.unwrap()@[i] == h@[at + i]
            &&& f.received == 0
            &&& f.length == (if at == 2 { short as u64 } else { network(h@, at) })
            &&& f.length < 9223372036854775808
            &&& short == 126 ==> f.length >= 126
            &&& short == 127 ==> f.length >= 65536
            &&& !control ==> f.length <= max_frame && f.length <= max_message
            &&& code == 0 ==> *final(size) == *old(size) + f.length
            &&& code == 1 || code == 2 ==> *final(size) == f.length
            &&& control ==> *final(size) == *old(size)
        }),
    no_unwind
))]
#[expect(
    clippy::question_mark,
    reason = "FromResidual lacks the no_unwind guarantee checked here"
)]
#[expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "header proves the header cut, mask offsets and message bound without unwind"
)]
fn header(
    h: &[u8; 14],
    filled: usize,
    role: Role,
    open: bool,
    size: &mut usize,
    max_frame: usize,
    max_message: usize,
) -> Result<Option<Frame>, ProtocolError> {
    #[cfg(verus_only)]
    proof! {
        reveal(spec::decide);
        let p = h@.take(filled as int);
        if h@[0] == 129 || h@[0] == 130 { spec::data_bits(h@[0]); }
        if filled >= at(h@) {
            assert forall|j: int| 0 <= j < at(h@) implies #[trigger] p[j] == h@[j] by {}
            spec::same_network(p, h@, at(h@));
        }
    }
    let (fin, opcode) = match start(h[0], open) {
        Ok(value) => value,
        Err(error) => return Err(error),
    };
    if filled == 1 {
        return Ok(None);
    }
    let (masked, short, key_at) = match layout(h[1], role, opcode) {
        Ok(value) => value,
        Err(error) => return Err(error),
    };
    if filled < key_at {
        return Ok(None);
    }
    let mut length = short as u64;
    if key_at > 2 {
        length = 0;
        let mut i = 2;
        #[cfg_attr(verus_only, verus_spec(
            invariant 2 <= i <= key_at <= 10, length == network(h@, i as int),
            decreases key_at - i,
        ))]
        while i < key_at {
            length = length << 8 | h[i] as u64;
            i += 1;
        }
    }
    let length = match admit(short, length, opcode, *size, max_frame, max_message) {
        Ok(value) => value,
        Err(error) => return Err(error),
    };
    let end = key_at + if masked { 4 } else { 0 };
    if filled < end {
        return Ok(None);
    }
    let key = if masked {
        Some([h[key_at], h[key_at + 1], h[key_at + 2], h[key_at + 3]])
    } else {
        None
    };
    match opcode {
        Opcode::Continuation => *size += length,
        Opcode::Text | Opcode::Binary => *size = length,
        _ => {}
    }
    Ok(Some(Frame {
        fin,
        opcode,
        key,
        length,
        received: 0,
    }))
}

/// The admitted fields of a short final client data frame at a message boundary.
#[inline]
#[cfg_attr(verus_only, verus_spec(r => ensures
    r.is_some() ==> ({
        let (op, len, key) = r.unwrap();
        &&& role == Role::Server && input.len() >= 6
        &&& input@[0] == 129 || input@[0] == 130
        &&& op == (if input@[0] == 129 { Opcode::Text } else { Opcode::Binary })
        &&& input@[1] & 128u8 != 0 && len == (input@[1] & 127u8) && len < 126
        &&& len <= limits.0 && len <= limits.1
        &&& key == [input@[2], input@[3], input@[4], input@[5]]
        &&& key@ == input@.subrange(2,6)
    }),
    no_unwind
))]
#[expect(
    clippy::indexing_slicing,
    reason = "short_masked checks the six-byte prefix before reading the key"
)]
pub(super) fn short_masked(
    input: &[u8],
    role: Role,
    limits: (usize, usize),
) -> Option<(Opcode, usize, [u8; 4])> {
    if !matches!(role, Role::Server) || input.len() < 6 {
        return None;
    }
    let second = input[1];
    let length = (second & 0x7f) as usize;
    if matches!(input[0], 0x81 | 0x82)
        && second & 0x80 != 0
        && length < 126
        && length <= limits.0
        && length <= limits.1
    {
        let op = if input[0] == 0x81 {
            Opcode::Text
        } else {
            Opcode::Binary
        };
        let key = [input[2], input[3], input[4], input[5]];
        #[cfg(verus_only)]
        proof! { assert(key@ =~= input@.subrange(2,6)); }
        Some((op, length, key))
    } else {
        None
    }
}

// Stop at the byte that completes or invalidates the header. In particular,
// do not look for a payload byte to trigger an empty frame.
#[cfg_attr(verus_only, verus_spec(r =>
    requires *old(filled) < 14, *old(size) <= limits.1,
    ensures *final(size) <= limits.1, *old(filled) <= *final(filled) <= 14,
        ({
            let (n,d) = spec::scan(old(h)@.take(*old(filled) as int), input@, role, open, *old(size), limits);
            &&& *final(filled) == *old(filled) + n && 0 <= n <= input.len()
            &&& final(h)@.take(*final(filled) as int) == old(h)@.take(*old(filled) as int) + input@.take(n)
            &&& *final(size) == spec::charged(d, *old(size))
            &&& d == match r { Ok((_, f)) => Ok(f), Err(e) => Err(e) }
        }),
        *old(filled) == 0 && !open && ready(input@, role, limits) ==> ({
            let f = r.unwrap().1.unwrap();
            &&& r.is_ok() && r.unwrap().1.is_some() && r.unwrap().0 == end(input@, role)
            &&& f.fin && f.opcode == (if input@[0] == 129 { Opcode::Text } else { Opcode::Binary })
            &&& input@[0] == 129 || input@[0] == 130
            &&& f.length == length(input@) && f.length + r.unwrap().0 == input.len()
            &&& f.key.is_some() ==> f.key.unwrap()@ == key_bytes(input@, role)
        }),
        r.is_ok() ==> ({
            let (n, frame) = r.unwrap();
            &&& n <= input.len()
            &&& *final(filled) == *old(filled) + n
            &&& final(h)@.take(*final(filled) as int) == old(h)@.take(*old(filled) as int) + input@.take(n as int)
            &&& frame.is_none() ==> n == input.len() && *final(filled) < 14 && *final(size) == *old(size)
            &&& frame.is_some() ==> ({
                let f = frame.unwrap();
                &&& n > 0 && f.received == 0
                &&& f.key.is_some() == (role == Role::Server)
                &&& f.opcode == Opcode::Continuation ==> open && *final(size) == *old(size) + f.length && f.length <= limits.0
                &&& f.opcode == Opcode::Text || f.opcode == Opcode::Binary ==> !open && *final(size) == f.length && f.length <= limits.0
                &&& f.opcode == Opcode::Close || f.opcode == Opcode::Ping || f.opcode == Opcode::Pong ==>
                    f.fin && f.length <= 125 && *final(size) == *old(size)
            })
        }),
    no_unwind
))]
#[expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "read_header proves the copied prefix and both cursor bounds without unwind"
)]
pub(super) fn read_header(
    input: &[u8],
    h: &mut [u8; 14],
    filled: &mut usize,
    role: Role,
    open: bool,
    size: &mut usize,
    limits: (usize, usize),
) -> Result<(usize, Option<Frame>), ProtocolError> {
    #[cfg(verus_only)]
    proof! { reveal(ready); reveal(spec::scan); assert(input@.take(0) =~= Seq::<u8>::empty()); }
    if *filled == 0 && !open {
        if let Some((opcode, length, key)) = short_masked(input, role, limits) {
            let frame = Frame {
                fin: true,
                opcode,
                key: Some(key),
                length,
                received: 0,
            };
            #[cfg(verus_only)]
            proof! {
                spec::short_data(input@, *size, limits);
                assert(old(h)@.take(0) =~= Seq::<u8>::empty());
                assert(at(input@) == 2);
                assert(frame.key.unwrap()@ =~= key_bytes(input@, role));
            }
            // Keep the header for the same resumable decoder state as the byte path.
            h[0] = input[0];
            h[1] = input[1];
            h[2] = input[2];
            h[3] = input[3];
            h[4] = input[4];
            h[5] = input[5];
            *filled = 6;
            *size = length;
            #[cfg(verus_only)]
            proof! { assert(h@.take(6) =~= input@.take(6)); }
            return Ok((6, Some(frame)));
        }
    }
    let mut n = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant n <= input.len(), *filled == *old(filled) + n, *filled < 14,
            *size == *old(size) <= limits.1,
            spec::scan(old(h)@.take(*old(filled) as int), input@.take(n as int), role, open, *size, limits) == (n as int, Ok(None::<Frame>)),
            *old(filled) == 0 && !open && ready(input@, role, limits) ==> n < end(input@, role),
            h@.take(*filled as int) == old(h)@.take(*old(filled) as int) + input@.take(n as int),
        decreases input.len() - n,
    ))]
    while n < input.len() {
        #[cfg(verus_only)]
        proof_decl! { let ghost prefix = h@.take(*filled as int); }
        h[*filled] = input[n];
        *filled += 1;
        n += 1;
        #[cfg(verus_only)]
        proof! {
            reveal(ready);
            assert(h@.take(*filled as int) =~= prefix.push(input@[n - 1]));
            assert(input@.take(n as int) =~= input@.take(n - 1).push(input@[n - 1]));
            assert(prefix.push(input@[n - 1]) =~= old(h)@.take(*old(filled) as int) + input@.take(n as int));
        }
        #[cfg(verus_only)]
        proof! {
            if *old(filled) == 0 && !open && ready(input@, role, limits) {
                assert(h@.take(n as int) =~= input@.take(n as int));
                assert forall|j: int| 0 <= j < n implies #[trigger] h@[j] == input@[j] by {
                    assert(h@.take(n as int)[j] == input@.take(n as int)[j]);
                }
                crate::wire_lemma::data_bits(h@[0]);
                if n >= 2 {
                    assert(h@[1] == input@[1]);
                    if n >= at(input@) {
                        assert(h@.take(at(input@)) =~= input@.take(at(input@)));
                        crate::wire_lemma::same_network(h@, input@, at(input@));
                    }
                }
                assert(data_prefix(h@, n as int, role, limits));
            }
        }
        #[cfg(verus_only)]
        proof! {
            let p = old(h)@.take(*old(filled) as int);
            assert(input@.take(n as int).drop_last() =~= input@.take(n - 1));
            spec::next(p, input@, n as int, role, open, *size, limits);
        }
        match header(h, *filled, role, open, size, limits.0, limits.1) {
            Ok(Some(frame)) => {
                #[cfg(verus_only)]
                proof! {
                    if *old(filled) == 0 && !open && ready(input@, role, limits) && frame.key.is_some() {
                        assert(frame.key.unwrap()@ =~= key_bytes(input@, role));
                    }
                }
                return Ok((n, Some(frame)));
            }
            Ok(None) => {}
            Err(error) => return Err(error),
        }
    }
    #[cfg(verus_only)]
    proof! { assert(input@.take(input@.len() as int) =~= input@); }
    Ok((n, None))
}
