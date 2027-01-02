//! Server-side HTTP/2 wire framing. One input event and one committed
//! output batch at a time. No stream table, clocks, HPACK or transport.
use super::frame_bytes::size;
#[cfg(any(feature = "alloc", verus_only))]
use super::frame_bytes::{advance, gather, magic, pending};
use super::settings::{self, Changes, Peer};
#[cfg(feature = "alloc")]
use alloc::{vec, vec::Vec};
#[cfg(all(kani, feature = "alloc"))]
#[path = "kani_frame.rs"]
mod kani_frame;
#[cfg(verus_only)]
use vstd::prelude::*;

/// RFC 9113 §3.4 client connection preface, before the first SETTINGS.
#[cfg_attr(verus_only, verus_verify)]
pub const PREFACE: &[u8; 24] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
#[cfg_attr(verus_only, verus_verify)]
pub(super) const HEADER: usize = 9;
#[cfg_attr(verus_only, verus_verify)]
const MASK: u32 = 0x7fff_ffff;
#[cfg_attr(verus_only, verus_verify)]
pub(super) const ACK: u8 = 1;
#[cfg_attr(verus_only, verus_verify)]
pub(super) const END_HEADERS: u8 = 4;
#[cfg_attr(verus_only, verus_verify)]
pub(super) const PADDED: u8 = 8;
#[cfg_attr(verus_only, verus_verify)]
pub(super) const PRIORITY: u8 = 32;

/// Connection failures unless wrapped by [`Payload::StreamError`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify)]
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
#[cfg_attr(verus_only, verus_verify)]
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
#[cfg_attr(verus_only, verus_verify)]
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

#[cfg_attr(verus_only, verus_spec(r => requires data.len() >= 4, ensures r == crate::be(data@)))]
fn word(data: &[u8]) -> u32 {
    data[0] as u32 * 16777216 + data[1] as u32 * 65536 + data[2] as u32 * 256 + data[3] as u32
}

#[derive(Clone, Copy)]
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Header {
    pub(super) len: usize,
    pub(super) ty: u8,
    pub(super) flags: u8,
    pub(super) stream: u32,
}

#[cfg_attr(verus_only, verus_spec(r =>
        requires bytes.len() == 9,
        ensures r == crate::parsed(bytes@, limit),
            r.is_ok() ==> r.unwrap().len <= limit && r.unwrap().len <= 16777215,
    ))]
fn read_header(bytes: &[u8], limit: usize) -> Result<Header, Error> {
    Ok(Header {
        len: size(bytes, limit).ok_or(Error::FrameSize)?,
        ty: bytes[3],
        flags: bytes[4],
        stream: word(&bytes[5..]) & MASK,
    })
}

#[cfg_attr(verus_only, verus_spec(r => ensures r@ == crate::octets(w)))]
fn octets(w: u32) -> [u8; 4] {
    [(w >> 24) as u8, (w >> 16) as u8, (w >> 8) as u8, w as u8]
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires start <= data.len(),
    ensures r == (forall|i: int| start <= i < data.len() ==> #[trigger] data@[i] == 0),
))]
fn zero_tail(data: &[u8], start: usize) -> bool {
    let mut i = start;
    #[cfg_attr(verus_only, verus_spec(
        invariant start <= i <= data.len(),
            forall|j: int| start <= j < i ==> #[trigger] data@[j] == 0,
        decreases data.len() - i,
    ))]
    while i < data.len() {
        if data[i] != 0 {
            return false;
        }
        i += 1;
    }
    true
}

impl Header {
    // Receivers ignore undefined flag bits; senders must leave them clear.
    #[cfg_attr(verus_only, verus_spec(r =>
        requires self.len == data.len(), self.decision(if self.ty == 9 { Some(self.stream) } else { None }).is_ok(),
        ensures r == self.outgoing(data@),
    ))]
    fn valid_output(self, data: &[u8]) -> bool {
        #[cfg(verus_only)]
        proof! {
            assert(1u8 | 8u8 == 9u8) by(bit_vector);
            assert(1u8 | 4u8 | 8u8 | 32u8 == 45u8) by(bit_vector);
        }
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
                self.content(data).is_ok() && zero_tail(data, self.len - data[0] as usize)
            }
            _ => true,
        }
    }
}

#[cfg(any(feature = "alloc", verus_only))]
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Input {
    pub(super) magic: usize,
    pub(super) first: bool,
    pub(super) block: Option<u32>,
    pub(super) buf: Vec<u8>,
    pub(super) current: Option<Header>,
    pub(super) skipped: usize,
}

#[cfg(any(feature = "alloc", verus_only))]
impl Input {
    #[cfg_attr(verus_only, verus_spec(r =>
        requires self.buf.len() == 9,
        ensures r == crate::admit_header(self.buf@, self.policy(limit)),
            r.is_ok() ==> r.unwrap().decision(self.block).is_ok() && r.unwrap().len <= limit
                && (!self.first || (r.unwrap().ty == 4 && r.unwrap().flags & 1 == 0)),
    ))]
    fn checked_header(&self, limit: usize) -> Result<Header, Error> {
        #[cfg(verus_only)]
        proof! { reveal(crate::admit_header); }
        let h = read_header(&self.buf, limit)?;
        if self.first && (h.ty != 4 || h.flags & ACK != 0) {
            return Err(Error::Protocol);
        }
        h.check(self.block)?;
        Ok(h)
    }

    #[cfg_attr(verus_only, verus_spec(r =>
        requires old(self).ready(limit), *old(used) == 0, limit <= 16777215,
        ensures *final(used) <= input.len(), final(self).buf.len() <= 9 + limit,
            final(self).first == old(self).first,
            final(self).scanned(r, input@.skip(*final(used) as int)) ==
                crate::scan(old(self).cursor(), old(self).policy(limit), input@),
            r == Ok(None) ==> final(self).ready(limit) && *final(used) == input.len() && final(self).block == old(self).block,
            r.is_err() ==> final(self).block == old(self).block,
            r.is_ok() && r.unwrap().is_some() ==> ({
                let h = r.unwrap().unwrap();
                &&& h.decision(old(self).block).is_ok()
                &&& final(self).block == h.successor()
                &&& final(self).magic == 24 && final(self).skipped == 0 && final(self).current.is_none()
                &&& final(self).buf.len() == (if h.skips() { 9int } else { 9 + h.len })
                &&& h.len <= limit
                &&& old(self).first ==> h.ty == 4 && h.flags & 1 == 0
            }),
    ))]
    fn collect(
        &mut self,
        mut input: &[u8],
        used: &mut usize,
        limit: usize,
    ) -> Result<Option<Header>, Error> {
        #[cfg(verus_only)]
        proof_decl! { let ghost offered = input@; }
        if self.magic < PREFACE.len() {
            let (n, valid, rest) = magic(input, &PREFACE[self.magic..]);
            #[cfg(verus_only)]
            proof! {
                assert(old(self).buf@ =~= Seq::<u8>::empty());
                crate::matched(self.policy(limit), PREFACE@.skip(self.magic as int), input@, n as int, valid);
                assert(PREFACE@.skip(self.magic as int).skip(n as int) =~= PREFACE@.skip(self.magic + n));
            }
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
            #[cfg(verus_only)]
            proof! {
                let all = old(self).buf@ + input@;
                if self.buf.len() == 9 {
                    assert(self.buf@ =~= all.take(9));
                    assert(rest@ =~= all.skip(9));
                    assert(self.buf@.skip(9) =~= Seq::<u8>::empty());
                } else { assert(self.buf@ =~= all); }
            }
            *used += n;
            if self.buf.len() < HEADER {
                return Ok(None);
            }
            #[cfg(verus_only)]
            proof! { assert(rest@ =~= offered.skip(*used as int)); }
            let h = self.checked_header(limit)?;
            if !h.discards_payload() {
                self.buf.reserve_exact(h.len);
            }
            self.current = Some(h);
            input = rest;
            h
        };
        #[cfg(verus_only)]
        proof_decl! { let ghost start = *used; }
        #[cfg(verus_only)]
        proof! {
            assert(input@ =~= offered.skip(*used as int));
            assert(crate::scan(old(self).cursor(), old(self).policy(limit), offered) ==
                crate::body(header, self.buf@.skip(9), self.skipped as int, input@));
        }
        let result = self.payload(header, input, used);
        #[cfg(verus_only)]
        proof! { assert(input@.skip(*used - start) =~= offered.skip(*used as int)); }
        Ok(result)
    }
}

#[cfg(all(test, feature = "alloc"))]
mod storage_tests {
    use super::*;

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
}

/// Wire order state for one server connection. Dropping it discards any
/// incomplete input and output; never resume that connection with a new codec.
#[cfg(any(feature = "alloc", verus_only))]
#[cfg_attr(verus_only, verus_verify)]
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

#[cfg(verus_only)]
verus! {
impl Codec {
    pub closed spec fn valid(&self) -> bool {
        &&& 16384 <= self.peer.max_frame_size <= 16777215
        &&& 16384 <= self.local_limit <= 16777215
        &&& self.sending.is_some() ==> self.awaiting.is_none() && 16384 <= self.sending.unwrap() <= 16777215
        &&& self.awaiting.is_some() ==> 16384 <= self.awaiting.unwrap() <= self.local_limit
        &&& self.written <= self.output.len() <= 9 + 16777215
        &&& self.input.buf.len() <= 9 + self.local_limit
        &&& self.failed.is_none() ==> if self.delivered {
            self.input.current.is_none() && self.input.skipped == 0 && self.input.magic == 24
        } else { self.input.ready(self.local_limit) }
    }

    pub closed spec fn outgoing_limits(&self) -> Peer { self.peer }

    pub closed spec fn has_ack(&self) -> bool { self.awaiting.is_some() }

    pub closed spec fn suffix(&self) -> Seq<u8> { self.output@.skip(self.written as int) }

    pub closed spec fn debt(&self) -> int { self.owed as int }

    // The driver sends one initial SETTINGS and no fragmented field blocks.
    pub closed spec fn phase(&self) -> bool {
        self.out_block.is_none() && (self.sending.is_some() ==> self.suffix().len() > 0)
    }

    pub open spec fn writing(&self) -> bool { self.valid() && self.phase() }

    pub closed spec fn fresh(&self) -> bool { self.sending.is_none() && self.written == 0 }

    pub open spec fn entry(&self) -> bool {
        self.writing() && (self.suffix().len() == 0 || self.fresh())
    }

    pub open spec fn extends(&self, a: &Self, ty: u8, flags: u8, stream: u32, d: Seq<u8>, ok: bool) -> bool {
        self.entry() && self.suffix().len() + d.len() <= 16384 && crate::shape(ty,flags,stream,d)
            && (ty != 4 || self.debt() > 0) ==> {
                &&& ok && a.entry()
                &&& a.suffix() == self.suffix() + crate::wire_header(ty,flags,stream,d.len() as int) + d
                &&& a.debt() == self.debt() - (if ty == 4 { 1int } else { 0 })
            }
    }

    pub closed spec fn advanced(&self, a: &Self, n: usize, ok: bool) -> bool {
        let done = ok && n == self.suffix().len() && self.sending.is_some();
        &&& ok == (n <= self.suffix().len())
        &&& !ok ==> *a == *self
        &&& ok ==> a.suffix() == self.suffix().skip(n as int)
        &&& a.input == self.input && a.delivered == self.delivered && a.failed == self.failed
        &&& a.owed == self.owed && a.peer == self.peer && a.out_block == self.out_block
        &&& if done {
            &&& a.sending.is_none() && a.awaiting == self.sending
            &&& a.local_limit == if self.sending.unwrap() > self.local_limit { self.sending.unwrap() } else { self.local_limit }
        } else { a.sending == self.sending && a.awaiting == self.awaiting && a.local_limit == self.local_limit }
    }

    spec fn eligible(&self, h: Header, d: Seq<u8>) -> bool {
        self.suffix().len() == 0 && self.legal(h, d)
    }

    spec fn legal(&self, h: Header, d: Seq<u8>) -> bool {
        &&& h.len == d.len() && h.len <= self.peer.max_frame_size
        &&& h.stream <= 2147483647 && h.decision(self.out_block).is_ok() && h.outgoing(d)
    }

    spec fn committed(&self, a: &Self, h: Header, d: Seq<u8>, ok: bool) -> bool {
        &&& !ok ==> *a == *self
        &&& ok ==> ({
            &&& self.eligible(h, d)
            &&& a.written == 0 && a.output@ == h.wire(d) && a.out_block == h.successor()
            &&& a.input == self.input && a.delivered == self.delivered && a.failed == self.failed
            &&& a.peer == self.peer && a.awaiting == self.awaiting && a.local_limit == self.local_limit
        })
    }

    pub closed spec fn sent(&self, a: &Self, ty: u8, flags: u8, stream: u32, d: Seq<u8>, ok: bool) -> bool {
        let h = Header { ty, flags, stream, len: d.len() as usize };
        &&& ok == (self.eligible(h, d) && (ty != 4 || (flags == 1 && self.owed > 0)))
        &&& self.committed(a, h, d, ok)
        &&& a.sending == self.sending
        &&& ok && ty == 4 ==> flags == 1 && d.len() == 0 && self.owed > 0
        &&& self.owed == a.owed + (if ok && ty == 4 { 1int } else { 0 })
    }

    spec fn batch(&self, a: &Self, h: Header, d: Seq<u8>, ok: bool) -> bool {
        &&& !ok ==> *a == *self
        &&& ok ==> ({
            &&& self.legal(h, d)
            &&& a.written == 0 && a.output@ == self.suffix() + h.wire(d)
            &&& a.out_block == h.successor()
            &&& a.input == self.input && a.delivered == self.delivered && a.failed == self.failed
            &&& a.peer == self.peer && a.awaiting == self.awaiting && a.local_limit == self.local_limit
        })
        &&& a.sending == self.sending
    }

    pub closed spec fn direct(&self, bytes: Seq<u8>) -> Option<(u32, u8, usize)> {
        if self.failed.is_some() || self.input.first || (!self.delivered && self.input.buf.len() != 0) || bytes.len() < 9 {
            None
        } else {
            match crate::parsed(bytes.take(9), self.local_limit) {
                Ok(h) if h.decision(self.input.block).is_ok() && h.ty == 0 && !h.padded_spec() => Some((h.stream, h.flags, h.len)),
                _ => None,
            }
        }
    }

    pub closed spec fn prefixed(&self, a: &Self, stream: u32, end: bool, len: usize, ok: bool) -> bool {
        let h = Header { ty: 0, flags: if end { 1 } else { 0 }, stream, len };
        &&& ok == (self.suffix().len() == 0 && len <= self.peer.max_frame_size &&
            stream <= 2147483647 && h.decision(self.out_block).is_ok())
        &&& !ok ==> *a == *self
        &&& ok ==> a.suffix() == h.wire(Seq::empty()) && a.out_block.is_none()
        &&& a.rx() == self.rx() && a.sending == self.sending
        &&& a.input == self.input && a.delivered == self.delivered
    }

    pub closed spec fn appended(&self, a: &Self, ty: u8, flags: u8, stream: u32, d: Seq<u8>, ok: bool) -> bool {
        let h = Header { ty, flags, stream, len: d.len() as usize };
        &&& ok == (self.written == 0 && self.sending.is_none() && self.output.len() + d.len() <= 16384 &&
            self.legal(h, d) && (ty != 4 || (flags == 1 && self.owed > 0)))
        &&& self.batch(a, h, d, ok)
        &&& self.owed == a.owed + (if ok && ty == 4 { 1int } else { 0 })
    }

    pub closed spec fn advertised(&self, a: &Self, limit: usize, ok: bool) -> bool {
        &&& self.committed(a, Header { ty: 4, flags: 0, stream: 0, len: 6 }, seq![0u8, 5u8] + crate::octets(limit as u32), ok)
        &&& a.owed == self.owed
        &&& ok ==> self.awaiting.is_none() && self.sending.is_none() && a.sending == Some(limit)
    }

    pub closed spec fn eof(&self) -> Result<(), Error> {
        if self.failed.is_some() { Err(self.failed.unwrap()) }
        else if !self.input.first && self.input.block.is_none() && (self.delivered || self.input.buf.len() == 0) { Ok(()) }
        else { Err(Error::Truncated) }
    }

    spec fn rx(&self) -> crate::Rx {
        crate::Rx {
            cursor: if self.delivered || self.failed.is_some() { crate::Cursor::Head(Seq::empty()) }
                    else { self.input.cursor() },
            policy: self.input.policy(self.local_limit), peer: self.peer, owed: self.owed,
            awaiting: self.awaiting, failed: self.failed,
        }
    }

    pub closed spec fn refines(&self, a: &Self, x: Seq<u8>, r: Result<Option<Frame>, Error>, n: usize) -> bool {
        &&& crate::bounded(self.rx().cursor)
        &&& crate::turn(self.rx(), x) == (crate::Turn { state: a.rx(), result: crate::report(r), tail: x.skip(n as int) })
    }

    pub closed spec fn received(&self, after: &Self, r: Result<Option<Frame>, Error>, n: usize) -> bool {
        &&& self.failed.is_some() ==> n == 0 && r == Err(self.failed.unwrap()) && *after == *self
        &&& after.failed == (if r.is_err() { Some(r.unwrap_err()) } else { None })
        &&& after.output@ == self.output@ && after.written == self.written && after.out_block == self.out_block
        &&& after.sending == self.sending
        &&& r.is_ok() ==> ({
            let event = r.unwrap();
            let settings = event.is_some() && event.unwrap().payload is Settings;
            let ack = event.is_some() && event.unwrap().payload is SettingsAck;
            &&& after.owed == self.owed + (if settings { 1int } else { 0 })
            &&& if ack {
                self.awaiting.is_some() && after.awaiting.is_none() && after.local_limit == self.awaiting.unwrap()
            } else { after.awaiting == self.awaiting && after.local_limit == self.local_limit }
            &&& event.is_none() ==> after.input.block == self.input.block
        })
    }
}
}

#[cfg(any(feature = "alloc", verus_only))]
impl Default for Codec {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(any(feature = "alloc", verus_only))]
#[cfg_attr(verus_only, verus_verify)]
impl Codec {
    /// Commit the server preface first: 100 concurrent streams and
    /// SETTINGS_NO_RFC7540_PRIORITIES=1. No input-sized allocation.
    #[cfg_attr(verus_only, verus_spec(c => ensures c.writing(), c.debt() == 0, c.suffix().len() == 21))]
    pub fn new() -> Self {
        initial_codec()
    }
}

#[cfg(any(feature = "alloc", verus_only))]
#[cfg_attr(verus_only, verus_spec(c => ensures c.valid(), c.owed == 0, c.failed.is_none(),
    c.input.first, c.input.magic == 0, c.input.block.is_none(), c.out_block.is_none(),
    c.local_limit == 16384, c.sending == Some(16384usize),
    c.suffix() == seq![0u8,0,12,4,0,0,0,0,0,0,3,0,0,0,100,0,9,0,0,0,1],
))]
fn initial_codec() -> Codec {
    Codec {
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
        peer: settings::initial_peer(),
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

#[cfg(any(feature = "alloc", verus_only))]
impl Codec {
    /// Current outgoing constraints.
    #[cfg_attr(verus_only, verus_spec(r => ensures r == self.outgoing_limits()))]
    pub fn peer(&self) -> Peer {
        self.peer
    }

    /// Consume through at most one frame. `None` needs more input. Retain
    /// `input[used..]` unchanged, including on error. An error is terminal.
    /// Call only when the machine has room to dispatch one more event.
    #[cfg_attr(verus_only, verus_spec(r =>
        requires old(self).valid(),
        ensures final(self).valid(), r.0 <= input.len(), old(self).received(final(self), r.1, r.0),
            r.1 == Ok(None) ==> r.0 == input.len(),
            final(self).suffix() == old(self).suffix(),
            old(self).writing() ==> final(self).writing() && (old(self).entry() ==> final(self).entry()),
            r.1.is_ok() ==> final(self).debt() == old(self).debt() + match r.1 {
                Ok(Some(f)) if f.payload is Settings => 1int, _ => 0int,
            },
            old(self).refines(final(self), input@, r.1, r.0),
    ))]
    pub fn receive(&mut self, input: &[u8]) -> (usize, Result<Option<Frame<'_>>, Error>) {
        if let Some(e) = self.failed {
            #[cfg(verus_only)]
            proof! { assert(input@.skip(0) =~= input@); }
            return (0, Err(e));
        }
        if self.delivered {
            self.input.buf.clear();
            self.delivered = false;
        }
        #[cfg(verus_only)]
        proof! {
            assert(self.input.cursor() == old(self).rx().cursor);
            assert(crate::bounded(old(self).rx().cursor));
            assert(input@.skip(input.len() as int) =~= Seq::<u8>::empty());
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
        let first = self.input.first;
        self.input.first = false;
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
            match result {
                Ok(payload) => Ok(Some(Frame {
                    stream: header.stream,
                    flags: header.flags,
                    len: header.len,
                    payload,
                })),
                Err(e) => Err(e),
            },
        )
    }

    /// Recognize unpadded DATA at a frame boundary. The caller must collect
    /// exactly `len` bytes before dispatch or resuming `receive`.
    #[cfg_attr(verus_only, verus_spec(r => ensures r == self.direct(bytes@)))]
    pub fn data_header(&self, bytes: &[u8]) -> Option<(u32, u8, usize)> {
        if self.failed.is_some()
            || self.input.first
            || (!self.delivered && !self.input.buf.is_empty())
            || bytes.len() < HEADER
        {
            return None;
        }
        let Ok(h) = read_header(&bytes[..HEADER], self.local_limit) else {
            return None;
        };
        if h.ty != 0 || h.padded() || h.check(self.input.block).is_err() {
            return None;
        }
        Some((h.stream, h.flags, h.len))
    }

    /// Consume the decoder at transport EOF. This checks frame boundaries,
    /// not stream completion or timers for outstanding acknowledgements.
    #[cfg_attr(verus_only, verus_spec(r => ensures r == self.eof()))]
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
    #[cfg_attr(verus_only, verus_spec(r => requires self.valid(), ensures r@ == self.suffix()))]
    pub fn pending(&self) -> &[u8] {
        pending(&self.output, self.written)
    }

    /// Record exactly the accepted bytes. Reject over-reporting without change.
    #[must_use]
    #[cfg_attr(verus_only, verus_spec(ok => requires old(self).valid(),
        ensures final(self).valid(), old(self).advanced(final(self), count, ok),
            ok == (count <= old(self).suffix().len()),
            ok ==> final(self).suffix() == old(self).suffix().skip(count as int),
            old(self).writing() ==> final(self).writing() && final(self).debt() == old(self).debt(),
    ))]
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
        #[cfg(verus_only)]
        proof! { assert(self.suffix() =~= old(self).suffix().skip(count as int)); }
        true
    }

    /// True from a complete local SETTINGS write through receipt of its ACK.
    #[cfg_attr(verus_only, verus_spec(r => ensures r == self.has_ack()))]
    pub fn awaiting_ack(&self) -> bool {
        self.awaiting.is_some()
    }

    /// Advertise a new receive frame size. Only one local SETTINGS may be
    /// outstanding; accept the larger limit until the peer confirms a decrease.
    #[cfg_attr(verus_only, verus_spec(r => requires old(self).valid(),
        ensures final(self).valid(), old(self).advertised(final(self), limit, r.is_ok()),
    ))]
    pub fn advertise(&mut self, limit: usize) -> Result<(), SendError> {
        if self.awaiting_ack() || self.sending.is_some() {
            return Err(SendError::Busy);
        }
        if !(settings::INITIAL..=settings::MAX).contains(&limit) {
            return Err(SendError::Invalid);
        }
        let [a, b, c, d] = octets(limit as u32);
        let data = [0, 5, a, b, c, d];
        #[cfg(verus_only)]
        proof! { assert(data@ =~= seq![0u8, 5u8] + crate::octets(limit as u32)); }
        self.commit(4, 0, 0, &data)?;
        self.sending = Some(limit);
        Ok(())
    }

    /// Commit one raw frame after shape, size and field-block checks. Only
    /// empty ACKs for received SETTINGS are allowed here. The machine owns
    /// stream legality, flow control and the order of ACKs after applying changes.
    /// A failed call does not replace the pending bytes.
    #[cfg_attr(verus_only, verus_spec(r => requires old(self).valid(),
        ensures final(self).valid(), old(self).sent(final(self), ty, flags, stream, data@, r.is_ok()),
            old(self).suffix().len() == 0 ==> old(self).extends(final(self),ty,flags,stream,data@,r.is_ok()),
    ))]
    pub fn send(&mut self, ty: u8, flags: u8, stream: u32, data: &[u8]) -> Result<(), SendError> {
        if !self.pending().is_empty() {
            return Err(SendError::Busy);
        }
        self.enqueue(ty, flags, stream, data)
    }

    /// Commit only an unpadded DATA header. Finish its exact payload before
    /// selecting any further output, even after a short write.
    #[cfg_attr(verus_only, verus_spec(r => requires old(self).valid(),
        ensures final(self).valid(), old(self).prefixed(final(self), stream, end, len, r.is_ok()),
            old(self).entry() && old(self).suffix().len() == 0 && 0 < stream <= 2147483647 && len <= 16384 ==>
                r.is_ok() && final(self).entry() && final(self).debt() == old(self).debt() &&
                final(self).suffix() == crate::wire_header(0,if end { 1 } else { 0 },stream,len as int),
    ))]
    pub fn data_prefix(&mut self, stream: u32, end: bool, len: usize) -> Result<(), SendError> {
        if len > self.peer.max_frame_size {
            return Err(SendError::Invalid);
        }
        let flags = if end { 1 } else { 0 };
        #[cfg(verus_only)]
        proof! {
            assert(flags & !9u8 == 0u8 && flags & 8u8 == 0u8) by(bit_vector) requires flags == 0 || flags == 1;
            let h = Header { ty: 0, flags, stream, len: 0 };
            assert(h.outgoing(Seq::empty()));
            assert(h.decision(self.out_block) == (Header { len, ..h }).decision(self.out_block));
        }
        self.send(0, flags, stream, &[])?;
        let [_, a, b, c] = octets(len as u32);
        self.output[0] = a;
        self.output[1] = b;
        self.output[2] = c;
        #[cfg(verus_only)]
        proof! { assert(self.suffix() =~= (Header { ty: 0, flags, stream, len }).wire(Seq::empty())); }
        Ok(())
    }

    /// Add to an unstarted batch, never to a partial write or local SETTINGS.
    #[cfg_attr(verus_only, verus_spec(r => requires old(self).valid(),
        ensures final(self).valid(), old(self).appended(final(self), ty, flags, stream, data@, r.is_ok()),
            old(self).suffix().len() != 0 ==> old(self).extends(final(self),ty,flags,stream,data@,r.is_ok()),
    ))]
    pub fn append(&mut self, ty: u8, flags: u8, stream: u32, data: &[u8]) -> Result<(), SendError> {
        if self.written != 0
            || self.sending.is_some()
            || data.len() > settings::INITIAL
            || self.output.len() > settings::INITIAL - data.len()
        {
            return Err(SendError::Busy);
        }
        self.enqueue(ty, flags, stream, data)
    }

    #[cfg_attr(verus_only, verus_spec(r => requires old(self).valid(),
        old(self).suffix().len() == 0 || (old(self).written == 0 && old(self).sending.is_none() && old(self).output.len() + data.len() <= 16384),
        ensures final(self).valid(), ({
            let h = Header { ty, flags, stream, len: data.len() };
            &&& r.is_ok() == (old(self).legal(h, data@) && (ty != 4 || (flags == 1 && old(self).owed > 0)))
            &&& old(self).batch(final(self), h, data@, r.is_ok())
            &&& old(self).extends(final(self),ty,flags,stream,data@,r.is_ok())
            &&& old(self).owed == final(self).owed + (if r.is_ok() && ty == 4 { 1int } else { 0 })
            &&& old(self).suffix().len() == 0 ==> old(self).sent(final(self), ty, flags, stream, data@, r.is_ok())
        }),
    ))]
    fn enqueue(&mut self, ty: u8, flags: u8, stream: u32, data: &[u8]) -> Result<(), SendError> {
        if ty == 4 && (flags != ACK || self.owed == 0) {
            return Err(SendError::Invalid);
        }
        self.encode_frame(ty, flags, stream, data)?;
        #[cfg(verus_only)]
        proof! {
            let h = Header { ty, flags, stream, len: data.len() };
            if old(self).suffix().len() == 0 { assert(self.output@ =~= h.wire(data@)); }
        }
        #[cfg(verus_only)]
        proof! {
            assert(self.suffix() =~= old(self).suffix() + crate::wire_header(ty, flags, stream, data.len() as int) + data@);
        }
        if ty == 4 {
            #[cfg(verus_only)]
            proof! {
                assert(1u8 & 1u8 == 1u8) by(bit_vector);
                assert(data.len() == 0);
            }
            self.owed -= 1;
        }
        Ok(())
    }

    #[cfg_attr(verus_only, verus_spec(r => requires old(self).valid(),
        ensures final(self).valid(), old(self).committed(final(self), Header { ty, flags, stream, len: data.len() }, data@, r.is_ok()),
            r.is_ok() == old(self).eligible(Header { ty, flags, stream, len: data.len() }, data@),
            final(self).owed == old(self).owed, final(self).sending == old(self).sending,
    ))]
    fn commit(&mut self, ty: u8, flags: u8, stream: u32, data: &[u8]) -> Result<(), SendError> {
        if !self.pending().is_empty() {
            return Err(SendError::Busy);
        }
        self.encode_frame(ty, flags, stream, data)?;
        #[cfg(verus_only)]
        proof! { assert(self.output@ =~= (Header { ty, flags, stream, len: data.len() }).wire(data@)); }
        Ok(())
    }

    #[cfg_attr(verus_only, verus_spec(r => requires old(self).valid(),
        old(self).suffix().len() == 0 || (old(self).written == 0 && old(self).sending.is_none() && old(self).output.len() + data.len() <= 16384),
        ensures final(self).valid(), old(self).batch(final(self), Header { ty, flags, stream, len: data.len() }, data@, r.is_ok()),
            r.is_ok() == old(self).legal(Header { ty, flags, stream, len: data.len() }, data@),
            final(self).owed == old(self).owed,
    ))]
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
        #[cfg(verus_only)]
        proof! { assert(self.output@ =~= old(self).suffix()); }
        // Grow small batches geometrically without doubling past the wire allowance.
        let needed = self.output.len() + HEADER + len;
        let mut target = 32usize;
        #[cfg_attr(verus_only, verus_spec(
            invariant 32 <= target <= 32768,
            decreases 32768 - target,
        ))]
        while target < needed && target < settings::INITIAL {
            target *= 2;
        }
        self.output
            .reserve_exact(needed.max(target) - self.output.len());
        self.output.extend_from_slice(&octets(len as u32)[1..]);
        self.output.extend_from_slice(&[ty, flags]);
        self.output.extend_from_slice(&octets(stream));
        self.output.extend_from_slice(data);
        self.written = 0;
        self.out_block = h.next_block();
        #[cfg(verus_only)]
        proof! { assert(self.output@ =~= old(self).suffix() + h.wire(data@)); }
        Ok(())
    }
}

/// Local commitment failed; neither case consumes any bytes.
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify)]
pub enum SendError {
    /// Finish the earlier frame or await the earlier settings receipt.
    Busy,
    /// Wrong frame shape, direction, sequence or size.
    Invalid,
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires h.decision(if h.ty == 9 { Some(h.stream) } else { None }).is_ok(),
        data.len() == (if h.skips() { 0int } else { h.len as int }),
    ensures ({
        let ack = h.ty == 4 && h.flags & 1 != 0;
        &&& crate::decoded(h, data@, first, *old(peer), *old(owed), old(awaiting).is_some()) ==
            match r { Ok(payload) => Ok(crate::observed(payload)), Err(e) => Err(e) }
        &&& *final(peer) == crate::peer_after(h, data@, first, *old(peer))
        &&& r.is_ok() ==> ((r.unwrap() is SettingsAck) == ack && (r.unwrap() is Settings) == (h.ty == 4 && !ack))
        &&& r.is_err() ==> *final(limit) == *old(limit) && *final(awaiting) == *old(awaiting)
        &&& r.is_ok() && ack ==> old(awaiting).is_some() && *final(limit) == old(awaiting).unwrap() && final(awaiting).is_none()
        &&& !ack ==> *final(limit) == *old(limit) && *final(awaiting) == *old(awaiting)
        &&& *final(owed) == *old(owed) + (if r.is_ok() && h.ty == 4 && !ack { 1int } else { 0 })
        &&& 16384 <= old(peer).max_frame_size <= 16777215 ==> 16384 <= final(peer).max_frame_size <= 16777215
    }),
))]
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
        6 => {
            let ping = [
                data[0], data[1], data[2], data[3], data[4], data[5], data[6], data[7],
            ];
            #[cfg(verus_only)]
            proof! { assert(ping@ =~= data@); }
            Payload::Ping(ping)
        }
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

#[cfg(all(test, feature = "alloc"))]
mod wire_tests {
    use super::*;

    #[test]
    fn full_padding_survives_payload_reservation_and_split() {
        let mut c = Codec::new();
        c.receive(PREFACE).1.unwrap();
        c.receive(&[0, 0, 0, 4, 0, 0, 0, 0, 0]).1.unwrap();
        let header = [0, 1, 0, 0, PADDED, 0, 0, 0, 1];
        assert_eq!(c.receive(&header), (9, Ok(None)));
        assert_eq!(c.input.buf, header);
        assert_eq!(c.receive(&[255]), (1, Ok(None)));
        let (n, event) = c.receive(&[0; 256]);
        assert_eq!(n, 255);
        let frame = event.unwrap().unwrap();
        assert_eq!(frame.len, 256);
        assert_eq!(frame.payload, Payload::Data(&[]));
        assert_eq!(&c.input.buf[..HEADER], &header);
    }

    #[test]
    fn batch_growth_and_append_limits() {
        let mut c = Codec::new();
        assert!(c.advance(c.pending().len()));
        let data = [0; settings::INITIAL];
        c.send(0, 0, 1, &data[..32]).unwrap();
        // Round 41 up to 64, but do not double again at an exact fit.
        assert_eq!(c.output.capacity(), 64);
        c.append(0, 0, 1, &data[..14]).unwrap();
        assert_eq!(c.pending().len(), 64);
        assert_eq!(c.output.capacity(), 64);
        assert_eq!(c.append(0, 0, 1, &data), Err(SendError::Busy));
        assert_eq!(c.pending().len(), 64);
        assert!(c.advance(64));
        c.send(0, 0, 1, &data[..140]).unwrap();
        assert_eq!(c.output.capacity(), 256);

        // The append contract also covers a fresh, empty output buffer.
        c.output.clear();
        c.append(0, 0, 1, &data).unwrap();
        assert_eq!(c.pending().len(), settings::INITIAL + HEADER);
        assert!(c.output.capacity() < 2 * settings::INITIAL);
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
}
