//! Frame admission, before payload allocation.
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

impl Opcode {
    #[cfg_attr(verus_only, verus_spec(r => ensures r == match self {
        Self::Continuation => 0u8, Self::Text => 1u8, Self::Binary => 2u8,
        Self::Close => 8u8, Self::Ping => 9u8, Self::Pong => 10u8,
    }))]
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
    #[cfg_attr(verus_only, verus_spec(r => ensures r == (self == Self::Close || self == Self::Ping || self == Self::Pong)))]
    pub fn is_control(self) -> bool {
        matches!(self, Self::Close | Self::Ping | Self::Pong)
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
    &&& r.is_ok() == (first & 112u8 == 0 &&
        ((code == 0 && open) || ((code == 1 || code == 2) && !open) ||
         ((code == 8 || code == 9 || code == 10) && fin)))
    &&& r.is_ok() ==> r.unwrap().0 == fin && r.unwrap().1 == match code {
        0 => Opcode::Continuation, 1 => Opcode::Text, 2 => Opcode::Binary,
        8 => Opcode::Close, 9 => Opcode::Ping, _ => Opcode::Pong,
    }
})))]
fn start(first: u8, open: bool) -> Result<(bool, Opcode), ProtocolError> {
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
    &&& r.is_ok() == ((second & 128u8 != 0) == (role == Role::Server) && (!control || n <= 125))
    &&& r.is_ok() ==> r.unwrap().0 == (role == Role::Server) && r.unwrap().1 == n &&
        r.unwrap().2 == (if n == 126 { 4usize } else if n == 127 { 10 } else { 2 })
})))]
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
        &&& r.is_ok() == (length < 9223372036854775808 && (short != 126 || length >= 126) &&
            (short != 127 || length >= 65536) && length <= usize::MAX &&
            (control || (length <= max_frame && total <= max_message)))
        &&& r.is_ok() ==> r.unwrap() == length
    }),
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
pub(super) struct Frame {
    pub(super) fin: bool,
    pub(super) opcode: Opcode,
    pub(super) key: Option<[u8; 4]>,
    pub(super) length: usize,
    pub(super) received: usize,
}

#[cfg_attr(verus_only, verus_spec(count =>
    requires *old(received) <= length, *old(used) <= available,
    ensures *final(received) == *old(received) + count, *final(received) <= length,
        *final(used) == *old(used) + count, *final(used) <= available,
        *final(received) == length || *final(used) == available,
))]
pub(super) fn consume(
    received: &mut usize,
    length: usize,
    used: &mut usize,
    available: usize,
) -> usize {
    let count = (length - *received).min(available - *used);
    *received += count;
    *used += count;
    count
}

#[cfg(verus_only)]
verus! {
    pub(super) open spec fn network(h: &[u8; 14], end: int) -> u64
        decreases end when end >= 2
    {
        if end <= 2 { 0 } else { (network(h, end - 1) << 8) | h@[end - 1] as u64 }
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires 1 <= filled <= 14, *old(size) <= max_message,
    ensures
        *final(size) <= max_message,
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
            &&& f.length == (if at == 2 { short as u64 } else { network(h, at) })
            &&& f.length < 9223372036854775808
            &&& short == 126 ==> f.length >= 126
            &&& short == 127 ==> f.length >= 65536
            &&& !control ==> f.length <= max_frame && f.length <= max_message
            &&& code == 0 ==> *final(size) == *old(size) + f.length
            &&& code == 1 || code == 2 ==> *final(size) == f.length
            &&& control ==> *final(size) == *old(size)
        }),
))]
pub(super) fn header(
    h: &[u8; 14],
    filled: usize,
    role: Role,
    open: bool,
    size: &mut usize,
    max_frame: usize,
    max_message: usize,
) -> Result<Option<Frame>, ProtocolError> {
    let (fin, opcode) = start(h[0], open)?;
    if filled == 1 {
        return Ok(None);
    }
    let (masked, short, key_at) = layout(h[1], role, opcode)?;
    if filled < key_at {
        return Ok(None);
    }
    let mut length = short as u64;
    if key_at > 2 {
        length = 0;
        let mut i = 2;
        #[cfg_attr(verus_only, verus_spec(
            invariant 2 <= i <= key_at <= 10, length == network(h, i as int),
            decreases key_at - i,
        ))]
        while i < key_at {
            length = length << 8 | h[i] as u64;
            i += 1;
        }
    }
    let length = admit(short, length, opcode, *size, max_frame, max_message)?;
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
