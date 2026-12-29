//! Incremental encoding and decoding of frames, without I/O.
//!
//! [`Decoder`] accepts input in arbitrary pieces, joins fragments and returns
//! whole messages and control frames. [`Encoder`] writes single frames and
//! refuses sequences that a peer would have to reject.
use crate::{utf8::Utf8, CloseCode, CloseFrame, Message};
use std::fmt;

/// The largest payload of a control frame.
pub const MAX_CONTROL_PAYLOAD: usize = 125;

/// The local side of a connection. Clients mask what they send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Sends masked frames and accepts only unmasked ones.
    Client,
    /// Sends unmasked frames and accepts only masked ones.
    Server,
}

/// The kind of a frame.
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
    fn from_bits(bits: u8) -> Option<Self> {
        Some(match bits {
            0x0 => Self::Continuation,
            0x1 => Self::Text,
            0x2 => Self::Binary,
            0x8 => Self::Close,
            0x9 => Self::Ping,
            0xa => Self::Pong,
            _ => return None,
        })
    }
    fn bits(self) -> u8 {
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
    pub fn is_control(self) -> bool {
        matches!(self, Self::Close | Self::Ping | Self::Pong)
    }
}

/// Bounds on what a peer may send. They are checked when a header arrives,
/// before its payload is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// Input that violates the protocol or a limit. The connection must fail.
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
    /// A frame exceeds [`Limits::max_frame`].
    FrameTooBig,
    /// A message exceeds [`Limits::max_message`].
    MessageTooBig,
    /// Text or a close reason is not UTF-8.
    InvalidUtf8,
    /// A close payload of a single byte.
    TruncatedCloseCode,
    /// A close code that must not appear on the wire.
    InvalidCloseCode(u16),
}

impl ProtocolError {
    /// The status to send when failing the connection.
    pub fn close_code(self) -> CloseCode {
        match self {
            Self::FrameTooBig | Self::MessageTooBig => CloseCode::TOO_BIG,
            Self::InvalidUtf8 => CloseCode::INVALID_DATA,
            _ => CloseCode::PROTOCOL,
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

#[derive(Debug)]
struct Frame {
    fin: bool,
    opcode: Opcode,
    key: Option<[u8; 4]>,
    length: usize,
    received: usize,
}

/// Fragments joined so far.
enum Partial {
    Text(String, Utf8),
    Binary(Vec<u8>),
}

/// An incremental decoder for one direction of a connection.
///
/// Memory grows with received payload, never with an announced length. Debug
/// output does not contain received payload.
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

impl Decoder {
    /// `role` is the local side, so a server expects masked frames.
    pub fn new(role: Role, limits: Limits) -> Self {
        Self {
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
        }
    }

    /// Decode until one item is complete or the input is exhausted. Return the
    /// number of bytes consumed. Without an item, that is all of them.
    ///
    /// Payload bytes may be unmasked in place, so pass each byte only once. Input
    /// after a close frame is discarded. An error is final: every later call
    /// returns it again.
    pub fn decode(&mut self, input: &mut [u8]) -> Result<(usize, Option<Event>), ProtocolError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        let result = self.advance(input);
        self.failure = result.as_ref().err().copied();
        result
    }

    /// Whether the input so far ends between messages. EOF elsewhere truncates.
    pub fn is_idle(&self) -> bool {
        self.filled == 0 && self.frame.is_none() && self.partial.is_none()
    }

    fn advance(&mut self, input: &mut [u8]) -> Result<(usize, Option<Event>), ProtocolError> {
        let mut used = 0;
        loop {
            if self.closed {
                return Ok((input.len(), None));
            }
            if self.frame.is_none() {
                let Some(byte) = input.get(used) else {
                    return Ok((used, None));
                };
                used += 1;
                self.header[self.filled] = *byte;
                self.filled += 1;
                self.frame = self.parse_header()?;
            }
            // The payload may be empty, so do not wait for another byte.
            if let Some(frame) = &mut self.frame {
                let count = (frame.length - frame.received).min(input.len() - used);
                let bytes = &mut input[used..used + count];
                let key = turned(frame.key.unwrap_or_default(), frame.received);
                frame.received += count;
                used += count;
                let done = frame.received == frame.length;
                let (fin, opcode) = (frame.fin, frame.opcode);
                if opcode.is_control() {
                    extend_masked(&mut self.control, key, bytes);
                } else {
                    match &mut self.partial {
                        Some(Partial::Text(text, state)) => {
                            // The check needs the plain bytes in one place.
                            apply_mask(key, 0, bytes);
                            state
                                .push(bytes, text)
                                .map_err(|_| ProtocolError::InvalidUtf8)?;
                        }
                        Some(Partial::Binary(data)) => extend_masked(data, key, bytes),
                        None => return Err(ProtocolError::UnexpectedContinuation),
                    }
                }
                if !done {
                    return Ok((used, None));
                }
                self.frame = None;
                self.filled = 0;
                if let Some(event) = self.finish(fin, opcode)? {
                    return Ok((used, Some(event)));
                }
            }
        }
    }

    /// Reject each violation at the first byte that proves it.
    fn parse_header(&mut self) -> Result<Option<Frame>, ProtocolError> {
        let first = self.header[0];
        let fin = first & 0x80 != 0;
        if first & 0x70 != 0 {
            return Err(ProtocolError::ReservedBits);
        }
        let bits = first & 0x0f;
        let opcode = Opcode::from_bits(bits).ok_or(ProtocolError::UnknownOpcode(bits))?;
        if self.filled == 1 {
            return match (opcode, &self.partial) {
                _ if opcode.is_control() && !fin => Err(ProtocolError::FragmentedControl),
                (Opcode::Continuation, None) => Err(ProtocolError::UnexpectedContinuation),
                (Opcode::Text | Opcode::Binary, Some(_)) => Err(ProtocolError::UnfinishedMessage),
                _ => Ok(None),
            };
        }
        let second = self.header[1];
        let masked = second & 0x80 != 0;
        match (self.role, masked) {
            (Role::Server, false) => return Err(ProtocolError::Unmasked),
            (Role::Client, true) => return Err(ProtocolError::Masked),
            _ => {}
        }
        let short = second & 0x7f;
        if opcode.is_control() && usize::from(short) > MAX_CONTROL_PAYLOAD {
            return Err(ProtocolError::ControlTooLong);
        }
        let extended = match short {
            126 => 2,
            127 => 8,
            _ => 0,
        };
        let key_at = 2 + extended;
        if self.filled < key_at {
            return Ok(None);
        }
        let mut length = u64::from(short);
        if extended > 0 {
            length = self.header[2..key_at]
                .iter()
                .fold(0, |sum, byte| sum << 8 | u64::from(*byte));
            if length >> 63 != 0 {
                return Err(ProtocolError::LengthOverflow);
            }
            if length < 126 || (extended == 8 && length <= 0xffff) {
                return Err(ProtocolError::NonMinimalLength);
            }
        }
        let length = usize::try_from(length).map_err(|_| ProtocolError::FrameTooBig)?;
        if !opcode.is_control() {
            if length > self.limits.max_frame {
                return Err(ProtocolError::FrameTooBig);
            }
            let before = match opcode {
                Opcode::Continuation => self.size,
                _ => 0,
            };
            if length > self.limits.max_message.saturating_sub(before) {
                return Err(ProtocolError::MessageTooBig);
            }
        }
        let end = key_at + if masked { 4 } else { 0 };
        if self.filled < end {
            return Ok(None);
        }
        let key = masked.then(|| {
            let mut key = [0; 4];
            key.copy_from_slice(&self.header[key_at..end]);
            key
        });
        match opcode {
            Opcode::Text => {
                self.partial = Some(Partial::Text(String::new(), Utf8::default()));
                self.size = length;
            }
            Opcode::Binary => {
                self.partial = Some(Partial::Binary(Vec::new()));
                self.size = length;
            }
            Opcode::Continuation => self.size += length,
            _ => self.control.clear(),
        }
        Ok(Some(Frame {
            fin,
            opcode,
            key,
            length,
            received: 0,
        }))
    }

    fn finish(&mut self, fin: bool, opcode: Opcode) -> Result<Option<Event>, ProtocolError> {
        Ok(match opcode {
            Opcode::Ping => Some(Event::Ping(std::mem::take(&mut self.control))),
            Opcode::Pong => Some(Event::Pong(std::mem::take(&mut self.control))),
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

fn parse_close(payload: &[u8]) -> Result<Option<CloseFrame>, ProtocolError> {
    let (code, reason) = match payload {
        [] => return Ok(None),
        [_] => return Err(ProtocolError::TruncatedCloseCode),
        [a, b, reason @ ..] => (u16::from_be_bytes([*a, *b]), reason),
    };
    let known = CloseCode::new(code).ok_or(ProtocolError::InvalidCloseCode(code))?;
    let reason = std::str::from_utf8(reason).map_err(|_| ProtocolError::InvalidUtf8)?;
    CloseFrame::new(known, reason)
        .map(Some)
        .map_err(|_| ProtocolError::ControlTooLong)
}

/// XOR `bytes` with the key. `offset` is the position of the first byte within
/// the payload. Applying the same key again restores the input.
pub fn apply_mask(key: [u8; 4], offset: usize, bytes: &mut [u8]) {
    let wide = widen(turned(key, offset));
    let (chunks, rest) = bytes.as_chunks_mut::<16>();
    for chunk in chunks {
        for (byte, mask) in chunk.iter_mut().zip(wide) {
            *byte ^= mask;
        }
    }
    for (byte, mask) in rest.iter_mut().zip(wide) {
        *byte ^= mask;
    }
}

/// The key as it applies from this position of the payload.
fn turned(mut key: [u8; 4], offset: usize) -> [u8; 4] {
    key.rotate_left(offset % 4);
    key
}

/// A fixed chunk size lets the compiler use wide registers.
fn widen(key: [u8; 4]) -> [u8; 16] {
    std::array::from_fn(|index| key[index % 4])
}

/// Append the bytes with the key applied, in one pass. The iterators have a
/// known length, so the loop has no checks. A key of zeros copies.
fn extend_masked(out: &mut Vec<u8>, key: [u8; 4], bytes: &[u8]) {
    let wide = widen(key);
    let (chunks, rest) = bytes.as_chunks::<16>();
    let mask = |chunk: &[u8; 16]| -> [u8; 16] { std::array::from_fn(|i| chunk[i] ^ wide[i]) };
    out.reserve(bytes.len());
    out.extend(chunks.iter().flat_map(mask));
    out.extend(rest.iter().zip(wide).map(|(byte, mask)| byte ^ mask));
}

/// A frame that must not be sent. Nothing was written.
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

/// Writes frames and tracks fragmentation.
///
/// Text content is not checked here, since a fragment may end inside a
/// character. The [`Payload`](crate::Payload) type ensures it for messages.
#[derive(Debug)]
pub struct Encoder {
    role: Role,
    open: bool,
    closed: bool,
}

impl Encoder {
    /// `role` is the local side.
    pub fn new(role: Role) -> Self {
        Self {
            role,
            open: false,
            closed: false,
        }
    }

    /// Append one frame to `out`. A client must pass a fresh unpredictable key
    /// for each frame.
    pub fn encode(
        &mut self,
        fin: bool,
        opcode: Opcode,
        payload: &[u8],
        key: Option<[u8; 4]>,
        out: &mut Vec<u8>,
    ) -> Result<(), EncodeError> {
        if self.closed {
            return Err(EncodeError::Closed);
        }
        if key.is_some() != (self.role == Role::Client) {
            return Err(EncodeError::MaskMismatch);
        }
        if opcode.is_control() {
            if !fin {
                return Err(EncodeError::FragmentedControl);
            }
            if payload.len() > MAX_CONTROL_PAYLOAD {
                return Err(EncodeError::ControlTooLong);
            }
            self.closed = opcode == Opcode::Close;
        } else {
            match (opcode == Opcode::Continuation, self.open) {
                (true, false) => return Err(EncodeError::UnexpectedContinuation),
                (false, true) => return Err(EncodeError::UnfinishedMessage),
                _ => self.open = !fin,
            }
        }
        out.reserve(payload.len() + 14);
        out.push(if fin { 0x80 } else { 0 } | opcode.bits());
        let mask = if key.is_some() { 0x80 } else { 0 };
        let length = payload.len();
        if length < 126 {
            out.push(mask | length as u8);
        } else if let Ok(length) = u16::try_from(length) {
            out.push(mask | 126);
            out.extend_from_slice(&length.to_be_bytes());
        } else {
            out.push(mask | 127);
            out.extend_from_slice(&(length as u64).to_be_bytes());
        }
        if let Some(key) = key {
            out.extend_from_slice(&key);
        }
        match key {
            Some(key) => extend_masked(out, key, payload),
            None => out.extend_from_slice(payload),
        }
        Ok(())
    }
}
