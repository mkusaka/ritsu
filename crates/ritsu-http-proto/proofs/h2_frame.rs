#![feature(proc_macro_hygiene, allocator_api)]
use vstd::prelude::*;
#[path = "../src/h2/frame.rs"]
mod frame;
#[path = "../src/h2/settings.rs"]
mod settings;
#[path = "../src/h2/frame_bytes.rs"]
mod frame_bytes;
fn main() {}

verus! {
use frame::{Error, Header, Input, Payload};
use settings::Peer;

// Standard library boundary: see docs/tcb.md. No capacity postcondition.
pub assume_specification<T, A: std::alloc::Allocator>[Vec::<T, A>::reserve_exact]
    (v: &mut Vec<T, A>, additional: usize)
    requires std::mem::size_of::<T>() == 1, old(v).len() + additional <= isize::MAX,
    ensures final(v)@ == old(v)@;

spec fn pair(b: Seq<u8>) -> (u16, u32) {
    ((b[0] * 256 + b[1]) as u16,
     (((b[2] * 256 + b[3]) * 256 + b[4]) * 256 + b[5]) as u32)
}

spec fn ordered(p: Peer, fixed: bool, raw: Seq<u8>) -> Result<Peer, Error>
    decreases raw.len(),
{
    if raw.len() < 6 { Ok(p) } else {
        let (id, v) = pair(raw);
        if id == 4 && v >= 2147483648 { Err(Error::FlowControl) }
        else if ((id == 2 || id == 9) && v >= 2)
            || (id == 5 && !(16384 <= v <= 16777215))
            || (id == 9 && fixed && (v == 1) != p.no_rfc7540_priorities) {
            Err(Error::Protocol)
        } else {
            let q = Peer {
                header_table_size: if id == 1 { v } else { p.header_table_size },
                enable_push: if id == 2 { v == 1 } else { p.enable_push },
                max_concurrent_streams: if id == 3 { Some(v) } else { p.max_concurrent_streams },
                initial_window_size: if id == 4 { v } else { p.initial_window_size },
                max_frame_size: if id == 5 { v as usize } else { p.max_frame_size },
                max_header_list_size: if id == 6 { Some(v) } else { p.max_header_list_size },
                no_rfc7540_priorities: if id == 9 { v == 1 } else { p.no_rfc7540_priorities },
            };
            ordered(q, fixed || id == 9, raw.skip(6))
        }
    }
}

spec fn be(b: Seq<u8>) -> u32 {
    (((b[0] * 256 + b[1]) * 256 + b[2]) * 256 + b[3]) as u32
}

spec fn parsed(b: Seq<u8>, limit: usize) -> Result<Header, Error> {
    let n = b[0] * 65536 + b[1] * 256 + b[2];
    if n > limit { Err(Error::FrameSize) } else {
        Ok(Header { len: n as usize, ty: b[3], flags: b[4], stream: be(b.skip(5)) & 0x7fff_ffff })
    }
}

impl Input {
    spec fn ready(&self, limit: usize) -> bool {
        &&& self.magic <= 24
        &&& self.magic < 24 ==> self.buf.len() == 0 && self.current.is_none()
        &&& match self.current {
            None => self.buf.len() < 9 && self.skipped == 0,
            Some(h) => self.collecting(h) && h.len <= limit && (!self.first || (h.ty == 4 && h.flags & 1 == 0)),
        }
    }

    spec fn collecting(&self, h: Header) -> bool {
        &&& self.current == Some(h)
        &&& h.len <= 16777215
        &&& h.decision(self.block).is_ok()
        &&& if h.skips() {
            self.buf.len() == 9 && self.skipped <= h.len
        } else {
            self.skipped == 0 && 9 <= self.buf.len() <= 9 + h.len
        }
    }

    spec fn remaining(&self, h: Header) -> int {
        if h.skips() { h.len - self.skipped } else { 9 + h.len - self.buf.len() }
    }
}


enum Event {
    Data(Seq<u8>), Headers(Seq<u8>), Priority, Reset(u32), Settings(Peer, Seq<u8>), Ack,
    Ping(Seq<u8>), GoAway(u32, u32, Seq<u8>), Window(u32), More(Seq<u8>),
    PriorityUpdate(u32, Seq<u8>), Skipped(u8), StreamError(Error),
}

spec fn observed(p: Payload) -> Event {
    match p {
        Payload::Data(d) => Event::Data(d@),
        Payload::Headers(d) => Event::Headers(d@),
        Payload::Priority => Event::Priority,
        Payload::Reset(w) => Event::Reset(w),
        Payload::Settings(c) => Event::Settings(c.before, c.raw@),
        Payload::SettingsAck => Event::Ack,
        Payload::Ping(b) => Event::Ping(b@),
        Payload::GoAway(id, code, debug) => Event::GoAway(id, code, debug@),
        Payload::WindowUpdate(w) => Event::Window(w),
        Payload::Continuation(d) => Event::More(d@),
        Payload::PriorityUpdate(id, d) => Event::PriorityUpdate(id, d@),
        Payload::Skipped(t) => Event::Skipped(t),
        Payload::StreamError(e) => Event::StreamError(e),
    }
}

spec fn decoded(h: Header, d: Seq<u8>, first: bool, p: Peer, owed: u32, waiting: bool)
    -> Result<Event, Error>
{
    match h.ty {
        0 | 1 => {
            let end = d.len() - (if h.padded_spec() { d[0] as int } else { 0 });
            let body = d.subrange(h.minimum(), end);
            if end < h.minimum() { Err(Error::Protocol) }
            else if h.ty == 0 { Ok(Event::Data(body)) } else { Ok(Event::Headers(body)) }
        },
        2 => if h.len == 5 { Ok(Event::Priority) } else { Ok(Event::StreamError(Error::FrameSize)) },
        3 => Ok(Event::Reset(be(d))),
        4 => if h.flags & 1 != 0 {
            if waiting { Ok(Event::Ack) } else { Err(Error::Protocol) }
        } else {
            match ordered(p, !first, d) {
                Err(e) => Err(e),
                Ok(_) => if owed == u32::MAX { Err(Error::EnhanceYourCalm) } else { Ok(Event::Settings(p, d)) },
            }
        },
        6 => Ok(Event::Ping(d)),
        7 => Ok(Event::GoAway(be(d) & 0x7fff_ffff, be(d.skip(4)), d.skip(8))),
        8 => {
            let n = be(d) & 0x7fff_ffff;
            if n != 0 { Ok(Event::Window(n)) } else if h.stream == 0 { Err(Error::Protocol) }
            else { Ok(Event::StreamError(Error::Protocol)) }
        },
        9 => Ok(Event::More(d)),
        16 => {
            let id = be(d) & 0x7fff_ffff;
            if id & 1 == 0 { Err(Error::Protocol) } else { Ok(Event::PriorityUpdate(id, d.skip(4))) }
        },
        _ => Ok(Event::Skipped(h.ty)),
    }
}

spec fn peer_after(h: Header, d: Seq<u8>, first: bool, p: Peer) -> Peer {
    if h.ty == 4 && h.flags & 1 == 0 && ordered(p, !first, d).is_ok() { ordered(p, !first, d).unwrap() }
    else { p }
}

spec fn octets(w: u32) -> Seq<u8> {
    seq![(w >> 24) as u8, (w >> 16) as u8, (w >> 8) as u8, w as u8]
}

impl Header {
    spec fn wire(self, data: Seq<u8>) -> Seq<u8> {
        octets(self.len as u32).skip(1) + seq![self.ty, self.flags] + octets(self.stream) + data
    }

    spec fn outgoing(self, d: Seq<u8>) -> bool {
        let allowed: u8 = match self.ty {
            0 => 9, 1 => 45, 4 | 6 => 1, 9 => 4, _ => 0,
        };
        &&& self.ty <= 9 && self.ty != 5
        &&& self.flags & !allowed == 0
        &&& self.ty == 2 ==> self.len == 5
        &&& self.ty == 7 ==> be(d) <= 2147483647
        &&& self.ty == 8 ==> 1 <= be(d) <= 2147483647
        &&& self.padded_spec() ==> self.minimum() + d[0] <= d.len() &&
            forall|i: int| d.len() - d[0] <= i < d.len() ==> #[trigger] d[i] == 0
    }

    spec fn skips(self) -> bool {
        (self.ty > 9 && self.ty != 16) || (self.ty == 2 && self.len != 5)
    }

    spec fn successor(self) -> Option<u32> {
        if (self.ty == 1 || self.ty == 9) && self.flags & 4 == 0 { Some(self.stream) } else { None }
    }

    spec fn padded_spec(self) -> bool {
        (self.ty == 0 || self.ty == 1 || self.ty == 5) && self.flags & 8 != 0
    }

    spec fn minimum(self) -> int {
        (if self.padded_spec() { 1int } else { 0 }) +
        (if self.ty == 5 { 4int } else if self.ty == 1 && self.flags & 32 != 0 { 5 } else { 0 })
    }

    spec fn decision(self, block: Option<u32>) -> Result<(), Error> {
        let t = self.ty;
        let n = self.len;
        let s = self.stream;
        let interleaved = match block {
            Some(id) => t != 9 || s != id,
            None => t == 9,
        };
        let wrong_id = if t == 1 { s % 2 != 1 }
            else if t <= 3 || t == 5 || t == 9 { s == 0 }
            else { (t == 4 || t == 6 || t == 7 || t == 16) && s != 0 };
        let bad_length = match t {
            0 | 1 | 5 => n < self.minimum(),
            3 | 8 => n != 4,
            4 => if self.flags & 1 != 0 { n != 0 } else { n % 6 != 0 },
            6 => n != 8,
            7 => n < 8,
            16 => n < 4,
            _ => false,
        };
        if interleaved || wrong_id { Err(Error::Protocol) }
        else if bad_length { Err(Error::FrameSize) }
        else if t == 4 && n > 192 { Err(Error::EnhanceYourCalm) }
        else if t == 5 { Err(Error::Protocol) }
        else { Ok(()) }
    }
}

// Stop after one event even if the first piece already completes it.
fn payload_cut(mut whole: Input, mut parts: Input, h: Header, bytes: &[u8], cut: usize)
    requires whole.collecting(h), parts.collecting(h), cut <= bytes.len(),
        whole.buf@ == parts.buf@, whole.skipped == parts.skipped,
        whole.block == parts.block, whole.magic == parts.magic, whole.first == parts.first,
{
    let mut used = 0;
    let mut split_used = 0;
    let event = whole.payload(h, bytes, &mut used);
    let first = parts.payload(h, &bytes[..cut], &mut split_used);
    let split_event = if first.is_some() { first } else {
        parts.payload(h, &bytes[cut..], &mut split_used)
    };
    assert(event == split_event);
    assert(used == split_used);
    assert(bytes@.skip(used as int) == bytes@.skip(split_used as int));
    assert(whole.buf@ =~= parts.buf@);
    assert(whole.block == parts.block && whole.current == parts.current);
    assert(whole.skipped == parts.skipped);
    assert(whole.magic == parts.magic && whole.first == parts.first);
}

// Applies to both the nine byte header and the complete frame, even
// with a buffered prefix or a second frame in the offered bytes.
fn split(mut whole: Vec<u8>, mut parts: Vec<u8>, input: &[u8], cut: usize, end: usize)
    requires whole@ == parts@, whole.len() <= end, cut <= input.len(),
{
    let (used, tail) = frame_bytes::gather(&mut whole, input, end);
    let (a, left) = frame_bytes::gather(&mut parts, &input[..cut], end);
    let (b, right) = frame_bytes::gather(&mut parts, &input[cut..], end);
    assert(used == a + b);
    assert(whole@ =~= parts@);
    assert(tail@ =~= left@ + right@);
}

// Compose both production gathers at a checked length. If the first slice
// already has the header, finish the payload from both parts of the split.
fn frame(input: &[u8], cut: usize, limit: usize)
    requires cut <= input.len(), input.len() >= 9,
{
    let mut whole = Vec::new();
    let mut parts = Vec::new();
    let (_, payload) = frame_bytes::gather(&mut whole, input, 9);
    let (a, left) = frame_bytes::gather(&mut parts, &input[..cut], 9);
    let (b, right) = frame_bytes::gather(&mut parts, &input[cut..], 9);
    assert(a + b == 9);
    assert(whole@ =~= parts@);
    let size = frame_bytes::size(&whole, limit);
    let split_size = frame_bytes::size(&parts, limit);
    assert(size == split_size);
    if let Some(n) = size {
        let end = 9 + n;
        let (used, tail) = frame_bytes::gather(&mut whole, payload, end);
        let (x, first) = frame_bytes::gather(&mut parts, left, end);
        let (y, second) = frame_bytes::gather(&mut parts, right, end);
        assert(used == x + y);
        assert(whole@ =~= parts@);
        assert(tail@ =~= first@ + second@);
        assert(whole@ =~= input@.take(9 + used));
        assert(tail@ =~= input@.skip(9 + used));
        assert(whole.len() <= 9 + limit);
    }
}

fn preface(input: &[u8], cut: usize, expected: &[u8])
    requires cut <= input.len(),
{
    let (used, ok, tail) = frame_bytes::magic(input, expected);
    let prefix = &input[..cut];
    let (a, valid, left) = frame_bytes::magic(prefix, expected);
    if !valid {
        assert(input@[a-1] != expected@[a-1]);
        if !ok && used < a { assert(prefix@[used-1] == expected@[used-1]); }
        assert(!ok && used == a);
        assert(tail@ =~= left@ + input@.skip(cut as int));
    } else {
        let suffix = &input[cut..];
        let (b, good, right) = frame_bytes::magic(suffix, &expected[a..]);
        if !ok && used <= a { assert(prefix@[used-1] == expected@[used-1]); }
        if !ok && used > a && (used < a+b || (good && used == a+b)) {
            assert(suffix@[used-1-a] == expected@.skip(a as int)[used-1-a]);
        }
        if !good { assert(input@[a+b-1] != expected@[a+b-1]); }
        assert(ok == good && used == a+b);
        assert(tail@ =~= left@ + right@);
    }
}

fn skipped(input: &[u8], cut: usize, room: usize)
    requires cut <= input.len(),
{
    let (used, tail) = frame_bytes::take(input, room);
    let (a, left) = frame_bytes::take(&input[..cut], room);
    let (b, right) = frame_bytes::take(&input[cut..], room - a);
    assert(used == a + b);
    assert(tail@ =~= left@ + right@);
}

fn write(data: &[u8], mut pos: usize, n: usize)
    requires pos <= data.len(),
{
    let before = frame_bytes::pending(data, pos);
    let ok = frame_bytes::advance(&mut pos, n, data.len());
    let after = frame_bytes::pending(data, pos);
    assert(ok ==> after@ =~= before@.skip(n as int));
    assert(!ok ==> after@ == before@);
}

#[cfg(h2_overread)]
fn overread(input: &[u8]) requires input.len() == 10 {
    let mut buf = Vec::new();
    let (n, _) = frame_bytes::gather(&mut buf, input, 9);
    assert(n == 10);
}

#[cfg(h2_oversize)]
fn oversize(header: &[u8]) requires header.len() == 9, header@[0] == 1 {
    let r = frame_bytes::size(header, 16384);
    assert(r.is_some());
}

#[cfg(h2_padding)]
fn padding(data: &[u8]) requires data.len() == 5 {
    let body = frame_bytes::fragment(data, 1, 2);
    assert(body.unwrap().len() == 4);
}

#[cfg(h2_replay)]
fn replay(data: &[u8]) requires data.len() == 9 {
    let mut pos = 0;
    frame_bytes::advance(&mut pos, 1, data.len());
    let rest = frame_bytes::pending(data, pos);
    assert(rest@ == data@);
}
}
