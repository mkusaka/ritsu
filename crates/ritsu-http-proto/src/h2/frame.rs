//! Server-side HTTP/2 wire framing. One input event and one committed
//! output batch at a time. No stream table, clocks, HPACK or transport.
use super::frame_bytes::{advance, fragment, gather, magic, pending, size, take};
use super::settings::{self, Changes, Peer};

/// RFC 9113 §3.4 client connection preface, before the first SETTINGS.
pub const PREFACE: &[u8; 24] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
const HEADER: usize = 9;
const MASK: u32 = 0x7fff_ffff;
const ACK: u8 = 1;
const END_HEADERS: u8 = 4;
const PADDED: u8 = 8;
const PRIORITY: u8 = 32;

/// Connection failures unless wrapped by [`Payload::StreamError`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Invalid client magic. Close without attempting another protocol.
    Preface,
    /// PROTOCOL_ERROR.
    Protocol,
    /// FRAME_SIZE_ERROR.
    FrameSize,
    /// FLOW_CONTROL_ERROR.
    FlowControl,
    /// ENHANCE_YOUR_CALM (entry budget exceeded).
    EnhanceYourCalm,
    /// EOF inside the handshake, a frame or a field block.
    Truncated,
}

/// One complete frame. Charge control budgets here, including skipped
/// extensions, ACKs, stream errors, tiny grants and empty non-final DATA.
#[derive(Debug, PartialEq, Eq)]
pub struct Frame<'a> {
    /// Stream identifier without the reserved bit, or zero for the connection.
    pub stream: u32,
    /// Wire flags. Interpret only bits defined for this type.
    pub flags: u8,
    /// Full payload length, including all padding. Debit this for DATA.
    pub len: usize,
    /// Validated payload borrowing the codec until the next operation.
    pub payload: Payload<'a>,
}

/// Frame contents after checking sizes and removing padding. Clients may
/// never send PUSH_PROMISE, so it yields a connection error instead.
#[derive(Debug, PartialEq, Eq)]
pub enum Payload<'a> {
    /// Application bytes (flag 1 ends the stream).
    Data(&'a [u8]),
    /// Field block fragment without deprecated priority fields.
    Headers(&'a [u8]),
    /// Deprecated priority signal; no dependency tree.
    Priority,
    /// RST_STREAM error code.
    Reset(u32),
    /// Apply changes in order, then send one empty SETTINGS ACK.
    Settings(Changes<'a>),
    /// Receipt for our sole outstanding local settings frame.
    SettingsAck,
    /// Opaque bytes; echo only if the ACK bit is clear.
    Ping([u8; 8]),
    /// Last stream, error code and debug bytes.
    GoAway(u32, u32, &'a [u8]),
    /// Nonzero increment, before checking the stream or connection balance.
    WindowUpdate(u32),
    /// More bytes for the open field block.
    Continuation(&'a [u8]),
    /// RFC 9218 prioritized request ID and field value. No push streams exist.
    PriorityUpdate(u32, &'a [u8]),
    /// Unrecognized type, payload discarded without storage.
    Skipped(u8),
    /// Recoverable stream error; exactly this frame has been consumed.
    StreamError(Error),
}

fn word(data: &[u8]) -> u32 {
    u32::from_be_bytes(data[..4].try_into().unwrap())
}

#[derive(Clone, Copy)]
struct Header {
    len: usize,
    ty: u8,
    flags: u8,
    stream: u32,
}

impl Header {
    fn read(bytes: &[u8], limit: usize) -> Result<Self, Error> {
        Ok(Self {
            len: size(bytes, limit).ok_or(Error::FrameSize)?,
            ty: bytes[3],
            flags: bytes[4],
            stream: word(&bytes[5..]) & MASK,
        })
    }

    fn padded(self) -> bool {
        matches!(self.ty, 0 | 1 | 5) && self.flags & PADDED != 0
    }

    fn prefix(self) -> usize {
        usize::from(self.padded())
            + match self.ty {
                1 if self.flags & PRIORITY != 0 => 5,
                5 => 4,
                _ => 0,
            }
    }

    // Reject impossible lengths before reserving any payload space.
    fn check(self, block: Option<u32>) -> Result<(), Error> {
        let Self {
            len,
            ty,
            flags,
            stream,
        } = self;
        if block != (ty == 9).then_some(stream) {
            return Err(Error::Protocol);
        }
        match ty {
            // Without push, neither direction has HEADERS on an even ID.
            1 if stream % 2 == 0 => return Err(Error::Protocol),
            0..=3 | 5 | 9 if stream == 0 => return Err(Error::Protocol),
            4 | 6 | 7 | 0x10 if stream != 0 => return Err(Error::Protocol),
            _ => (),
        }
        match ty {
            0 | 1 | 5 if len < self.prefix() => Err(Error::FrameSize),
            3 | 8 if len != 4 => Err(Error::FrameSize),
            4 if len % 6 != 0 || (flags & ACK != 0 && len != 0) => Err(Error::FrameSize),
            4 if len / 6 > settings::ENTRIES => Err(Error::EnhanceYourCalm),
            5 => Err(Error::Protocol),
            6 if len != 8 => Err(Error::FrameSize),
            7 if len < 8 => Err(Error::FrameSize),
            0x10 if len < 4 => Err(Error::FrameSize),
            _ => Ok(()),
        }
    }

    // Receivers ignore undefined flag bits; senders must leave them clear.
    fn valid_output(self, data: &[u8]) -> bool {
        let allowed = match self.ty {
            0 => 1 | PADDED,
            1 => 1 | END_HEADERS | PADDED | PRIORITY,
            2 | 3 | 7 | 8 => 0,
            4 | 6 => ACK,
            9 => END_HEADERS,
            _ => return false,
        };
        if self.flags & !allowed != 0 {
            return false;
        }
        match self.ty {
            2 => self.len == 5,
            7 => word(data) <= MASK,
            8 => (1..=MASK).contains(&word(data)),
            _ if self.padded() => {
                self.content(data).is_ok()
                    && data[self.len - data[0] as usize..].iter().all(|&b| b == 0)
            }
            _ => true,
        }
    }

    fn next_block(self) -> Option<u32> {
        (matches!(self.ty, 1 | 9) && self.flags & END_HEADERS == 0).then_some(self.stream)
    }

    fn discard(self) -> bool {
        !matches!(self.ty, 0..=9 | 0x10) || (self.ty == 2 && self.len != 5)
    }

    fn content(self, data: &[u8]) -> Result<&[u8], Error> {
        let pad = if self.padded() { data[0] as usize } else { 0 };
        fragment(data, self.prefix(), pad).ok_or(Error::Protocol)
    }
}

struct Input {
    magic: usize,
    first: bool,
    block: Option<u32>,
    buf: Vec<u8>,
    current: Option<Header>,
    skipped: usize,
}

impl Input {
    fn collect(
        &mut self,
        mut input: &[u8],
        used: &mut usize,
        limit: usize,
    ) -> Result<Option<Header>, Error> {
        if self.magic < PREFACE.len() {
            let (n, valid, rest) = magic(input, &PREFACE[self.magic..]);
            *used += n;
            if !valid {
                return Err(Error::Preface);
            }
            self.magic += n;
            if self.magic < PREFACE.len() {
                return Ok(None);
            }
            input = rest;
        }
        let header = if let Some(h) = self.current {
            h
        } else {
            let (n, rest) = gather(&mut self.buf, input, HEADER);
            *used += n;
            if self.buf.len() < HEADER {
                return Ok(None);
            }
            let h = Header::read(&self.buf, limit)?;
            if self.first && (h.ty != 4 || h.flags & ACK != 0) {
                return Err(Error::Protocol);
            }
            h.check(self.block)?;
            if !h.discard() {
                self.buf.reserve_exact(h.len);
            }
            self.current = Some(h);
            input = rest;
            h
        };
        if header.discard() {
            let (n, _) = take(input, header.len - self.skipped);
            self.skipped += n;
            *used += n;
            if self.skipped < header.len {
                return Ok(None);
            }
        } else {
            let end = HEADER + header.len;
            *used += gather(&mut self.buf, input, end).0;
            if self.buf.len() < end {
                return Ok(None);
            }
        }
        self.current = None;
        self.skipped = 0;
        self.block = header.next_block();
        Ok(Some(header))
    }
}

#[test]
fn discard_and_rejection_do_not_reserve_payload() {
    let mut c = Codec::new();
    assert_eq!(c.receive(PREFACE), (24, Ok(None)));
    assert_eq!(c.receive(&[0, 0, 0, 4, 0, 0, 0, 0, 0]).0, HEADER);
    let capacity = c.input.buf.capacity();
    assert_eq!(c.receive(&[0, 64, 0, 99, 0, 0, 0, 0, 0]), (9, Ok(None)));
    assert_eq!(c.receive(&[0; 16383]), (16383, Ok(None)));
    assert_eq!(c.input.buf.capacity(), capacity);
    let (used, event) = c.receive(&[0, 1]);
    assert_eq!(used, 1);
    assert_eq!(event.unwrap().unwrap().payload, Payload::Skipped(99));
    assert_eq!(
        c.receive(&[0, 64, 1, 0, 0, 0, 0, 0, 1]),
        (9, Err(Error::FrameSize))
    );
    assert_eq!(c.input.buf.capacity(), capacity);
}

/// Wire order state for one server connection. Dropping it discards any
/// incomplete input and output; never resume that connection with a new codec.
pub struct Codec {
    input: Input,
    delivered: bool,
    failed: Option<Error>,
    peer: Peer,
    local_limit: usize,
    awaiting: Option<usize>,
    sending: Option<usize>,
    owed: u32,
    output: Vec<u8>,
    written: usize,
    out_block: Option<u32>,
}

impl Default for Codec {
    fn default() -> Self {
        Self::new()
    }
}

impl Codec {
    /// Commit the server preface first: 100 concurrent streams and
    /// SETTINGS_NO_RFC7540_PRIORITIES=1. No input-sized allocation.
    pub fn new() -> Self {
        Self {
            input: Input {
                magic: 0,
                first: true,
                block: None,
                buf: Vec::new(),
                current: None,
                skipped: 0,
            },
            delivered: false,
            failed: None,
            peer: Peer::default(),
            local_limit: settings::INITIAL,
            awaiting: None,
            sending: Some(settings::INITIAL),
            owed: 0,
            output: vec![
                0, 0, 12, 4, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 100, 0, 9, 0, 0, 0, 1,
            ],
            written: 0,
            out_block: None,
        }
    }

    /// Current outgoing constraints.
    pub fn peer(&self) -> Peer {
        self.peer
    }

    /// Consume through at most one frame. `None` needs more input. Retain
    /// `input[used..]` unchanged, including on error. An error is terminal.
    /// Call only when the machine has room to dispatch one more event.
    pub fn receive(&mut self, input: &[u8]) -> (usize, Result<Option<Frame<'_>>, Error>) {
        if let Some(e) = self.failed {
            return (0, Err(e));
        }
        if self.delivered {
            self.input.buf.clear();
            self.delivered = false;
        }
        let mut used = 0;
        let header = match self.input.collect(input, &mut used, self.local_limit) {
            Ok(Some(h)) => h,
            Ok(None) => return (used, Ok(None)),
            Err(e) => {
                self.failed = Some(e);
                return (used, Err(e));
            }
        };
        self.delivered = true;
        let first = std::mem::take(&mut self.input.first);
        let result = decode(
            header,
            &self.input.buf[HEADER..],
            first,
            &mut self.peer,
            &mut self.owed,
            &mut self.awaiting,
            &mut self.local_limit,
        );
        if let Err(e) = result {
            self.failed = Some(e);
        }
        (
            used,
            result.map(|payload| {
                Some(Frame {
                    stream: header.stream,
                    flags: header.flags,
                    len: header.len,
                    payload,
                })
            }),
        )
    }

    /// Recognize unpadded DATA at a frame boundary. Only this shape leaves
    /// all codec state unchanged. The caller must collect exactly `len` bytes
    /// after the header before dispatching or resuming `receive`.
    #[cfg(feature = "unstable-h2")]
    pub fn data_header(&self, bytes: &[u8]) -> Option<(u32, u8, usize)> {
        if self.failed.is_some()
            || self.input.first
            || (!self.delivered && !self.input.buf.is_empty())
        {
            return None;
        }
        let h = Header::read(bytes.get(..HEADER)?, self.local_limit).ok()?;
        h.check(self.input.block).ok()?;
        (h.ty == 0 && !h.padded()).then_some((h.stream, h.flags, h.len))
    }

    /// Consume the decoder at transport EOF. This checks frame boundaries,
    /// not stream completion or timers for outstanding acknowledgements.
    pub fn finish(self) -> Result<(), Error> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        if self.input.first
            || self.input.block.is_some()
            || (!self.delivered && !self.input.buf.is_empty())
        {
            return Err(Error::Truncated);
        }
        Ok(())
    }

    /// Unwritten suffix of the committed batch. A cancelled transport poll
    /// that wrote nothing needs no call to `advance`.
    pub fn pending(&self) -> &[u8] {
        pending(&self.output, self.written)
    }

    /// Record exactly the accepted bytes. Reject over-reporting without change.
    #[must_use]
    pub fn advance(&mut self, count: usize) -> bool {
        if !advance(&mut self.written, count, self.output.len()) {
            return false;
        }
        if self.pending().is_empty() {
            if let Some(limit) = self.sending.take() {
                self.awaiting = Some(limit);
                self.local_limit = self.local_limit.max(limit);
            }
        }
        true
    }

    /// True from a complete local SETTINGS write through receipt of its ACK.
    pub fn awaiting_ack(&self) -> bool {
        self.awaiting.is_some()
    }

    /// Advertise a new receive frame size. Only one local SETTINGS may be
    /// outstanding; accept the larger limit until the peer confirms a decrease.
    pub fn advertise(&mut self, limit: usize) -> Result<(), SendError> {
        if self.awaiting_ack() || self.sending.is_some() {
            return Err(SendError::Busy);
        }
        if !(settings::INITIAL..=settings::MAX).contains(&limit) {
            return Err(SendError::Invalid);
        }
        let [a, b, c, d] = (limit as u32).to_be_bytes();
        if !self.pending().is_empty() {
            return Err(SendError::Busy);
        }
        self.encode_frame(4, 0, 0, &[0, 5, a, b, c, d])?;
        self.sending = Some(limit);
        Ok(())
    }

    /// Commit one raw frame after shape, size and field-block checks. Only
    /// empty ACKs for received SETTINGS are allowed here. The machine owns
    /// stream legality, flow control and the order of ACKs after applying changes.
    /// A failed call does not replace the pending bytes.
    pub fn send(&mut self, ty: u8, flags: u8, stream: u32, data: &[u8]) -> Result<(), SendError> {
        if !self.pending().is_empty() {
            return Err(SendError::Busy);
        }
        self.commit(ty, flags, stream, data)
    }

    /// Commit just the header of unpadded DATA. The caller must finish the
    /// exact payload after this prefix before selecting any further output.
    #[cfg(feature = "unstable-h2")]
    pub fn data_prefix(&mut self, stream: u32, end: bool, len: usize) -> Result<(), SendError> {
        if len > self.peer.max_frame_size {
            return Err(SendError::Invalid);
        }
        self.send(0, u8::from(end), stream, &[])?;
        self.output[..3].copy_from_slice(&(len as u32).to_be_bytes()[1..]);
        Ok(())
    }

    /// Add a frame to an unstarted batch, never to a partial write or local SETTINGS.
    /// As for `send`, the caller owns stream order and flow control.
    pub fn append(&mut self, ty: u8, flags: u8, stream: u32, data: &[u8]) -> Result<(), SendError> {
        if self.written != 0
            || self.sending.is_some()
            || self.output.len() + data.len() > settings::INITIAL
        {
            return Err(SendError::Busy);
        }
        self.commit(ty, flags, stream, data)
    }

    fn commit(&mut self, ty: u8, flags: u8, stream: u32, data: &[u8]) -> Result<(), SendError> {
        if ty == 4 && (flags != ACK || self.owed == 0) {
            return Err(SendError::Invalid);
        }
        self.encode_frame(ty, flags, stream, data)?;
        if ty == 4 {
            self.owed -= 1;
        }
        Ok(())
    }

    fn encode_frame(
        &mut self,
        ty: u8,
        flags: u8,
        stream: u32,
        data: &[u8],
    ) -> Result<(), SendError> {
        let len = data.len();
        let h = Header {
            len,
            ty,
            flags,
            stream,
        };
        if stream > MASK
            || len > self.peer.max_frame_size
            || h.check(self.out_block).is_err()
            || !h.valid_output(data)
        {
            return Err(SendError::Invalid);
        }
        if self.pending().is_empty() {
            self.output.clear();
        }
        // Grow small batches geometrically without doubling past the wire allowance.
        let needed = self.output.len() + HEADER + len;
        if needed > self.output.capacity() {
            let target = needed
                .next_power_of_two()
                .min(settings::INITIAL + HEADER)
                .max(needed);
            self.output.reserve_exact(target - self.output.len());
        }
        self.output
            .extend_from_slice(&(len as u32).to_be_bytes()[1..]);
        self.output.extend_from_slice(&[ty, flags]);
        self.output.extend_from_slice(&stream.to_be_bytes());
        self.output.extend_from_slice(data);
        self.written = 0;
        self.out_block = h.next_block();
        Ok(())
    }
}

/// Local commitment failed; neither case consumes any bytes.
#[derive(Debug, PartialEq, Eq)]
pub enum SendError {
    /// Finish the earlier frame or await the earlier settings receipt.
    Busy,
    /// Wrong frame shape, direction, sequence or size.
    Invalid,
}

fn decode<'a>(
    h: Header,
    data: &'a [u8],
    first: bool,
    peer: &mut Peer,
    owed: &mut u32,
    awaiting: &mut Option<usize>,
    limit: &mut usize,
) -> Result<Payload<'a>, Error> {
    Ok(match h.ty {
        0 => Payload::Data(h.content(data)?),
        1 => Payload::Headers(h.content(data)?),
        2 if h.len != 5 => Payload::StreamError(Error::FrameSize),
        2 => Payload::Priority,
        3 => Payload::Reset(word(data)),
        4 if h.flags & ACK != 0 => {
            *limit = awaiting.take().ok_or(Error::Protocol)?;
            Payload::SettingsAck
        }
        4 => {
            let changes = settings::apply(peer, data, first)?;
            *owed = owed.checked_add(1).ok_or(Error::EnhanceYourCalm)?;
            Payload::Settings(changes)
        }
        6 => Payload::Ping(data.try_into().unwrap()),
        7 => Payload::GoAway(word(data) & MASK, word(&data[4..]), &data[8..]),
        8 => match word(data) & MASK {
            0 if h.stream == 0 => return Err(Error::Protocol),
            0 => Payload::StreamError(Error::Protocol),
            n => Payload::WindowUpdate(n),
        },
        9 => Payload::Continuation(data),
        0x10 => {
            let target = word(data) & MASK;
            if target & 1 == 0 {
                return Err(Error::Protocol);
            }
            Payload::PriorityUpdate(target, &data[4..])
        }
        ty => Payload::Skipped(ty),
    })
}

#[test]
fn frame_storage_and_wire_limits() {
    let mut c = Codec::new();
    assert!(c.advance(c.pending().len()));
    let data = [0; 16_384];
    assert_eq!(c.send(0, 0, MASK + 1, &data), Err(SendError::Invalid));
    assert_eq!(c.send(0, 0, MASK, &[0; 16_385]), Err(SendError::Invalid));
    c.send(0, 0, MASK, &data).unwrap();
    assert_eq!(c.pending().len(), HEADER + data.len());
    // Allow allocator rounding, but not a multiple of the payload per header byte.
    assert!(c.output.capacity() <= 2 * c.pending().len());

    c.receive(PREFACE).1.unwrap();
    c.receive(&[0, 0, 0, 4, 0, 0, 0, 0, 0]).1.unwrap();
    let capacity = c.input.buf.capacity();
    assert_eq!(c.receive(&[0, 64, 0, 2, 0, 0, 0, 0, 1]), (9, Ok(None)));
    assert_eq!(c.input.buf.capacity(), capacity);
    assert_eq!(
        c.receive(&data).1.unwrap().unwrap().payload,
        Payload::StreamError(Error::FrameSize)
    );
}
