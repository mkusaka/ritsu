#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/h2/frame.rs"]
mod frame;
#[path = "../src/h2/settings.rs"]
mod settings;
#[path = "../src/h2/frame_bytes.rs"]
mod frame_bytes;
fn main() {}

verus! {
use frame::{Error, Header, Input};
use settings::Peer;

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

impl Input {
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


impl Header {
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
