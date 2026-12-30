//! One irrevocable selection, transport attempt or flush. The codec owns
//! the prefix; two DATA frames can follow it without copying their bodies.
pub(super) use super::Codec as Batch;
#[cfg(verus_only)]
pub(super) use crate::wire_header as header;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
pub(super) open spec fn prefix(c: Batch) -> Seq<u8> { c.suffix() }
pub(super) uninterp spec fn bytes<P>(p: P) -> Seq<u8>;
pub(super) uninterp spec fn accepted<W>(w: W) -> Seq<u8>;
pub(super) uninterp spec fn covered<W>(w: W) -> int;

pub(super) open spec fn tail<P>(p: Option<(P, usize)>) -> Seq<u8> {
    match p { None => Seq::empty(), Some((cmd, pos)) => bytes(cmd).skip(pos as int) }
}
pub(super) open spec fn valid<P>(c: Batch, p: Option<(P, usize)>) -> bool {
    &&& c.writing() && prefix(c).len() <= 16393
    &&& match p { None => true, Some((cmd, pos)) => pos < bytes(cmd).len() <= 16384 && prefix(c).len() <= 9 }
}
pub(super) open spec fn remaining<P>(c: Batch, p: Option<(P, usize)>) -> Seq<u8> {
    prefix(c) + tail(p)
}
pub(super) open spec fn count(r: Result<Option<usize>, ()>) -> int {
    match r { Ok(Some(n)) => n as int, _ => 0 }
}
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Payload: Sized {
    #[cfg_attr(verus_only, verus_spec(b => ensures b@ == bytes(*self)))]
    fn data(&self) -> &[u8];
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Transport: Sized {
    #[cfg_attr(verus_only, verus_spec(r => ensures
        0 <= count(r) <= first.len() + second.len(),
        accepted(*final(self)) == accepted(*old(self)) + (first@ + second@).take(count(r)),
        covered(*final(self)) == covered(*old(self)),
    ))]
    fn write(
        &mut self,
        prefix: &[u8],
        first: (&[u8], &[u8]),
        second: (&[u8], &[u8]),
    ) -> Result<Option<usize>, ()>;

    #[cfg_attr(verus_only, verus_spec(r => ensures
        accepted(*final(self)) == accepted(*old(self)),
        covered(*final(self)) == if r == Ok(true) { accepted(*old(self)).len() as int } else { covered(*old(self)) },
    ))]
    fn flush(&mut self) -> Result<bool, ()>;
}

#[cfg_attr(verus_only, verus_spec(
    requires old(c).entry(), crate::shape(ty,flags,id,data@), ty == 4 ==> old(c).debt() > 0,
        prefix(*old(c)).len() + data.len() <= 16384,
        *old(selected) + 9 + data.len() <= u64::MAX,
    ensures final(c).entry(), final(c).debt() == old(c).debt() - (if ty == 4 { 1int } else { 0 }),
        prefix(*final(c)).len() <= 16393,
        prefix(*final(c)) == prefix(*old(c)) + header(ty, flags, id, data.len() as int) + data@,
        *final(selected) == *old(selected) + 9 + data.len(),
        *final(selected) - prefix(*final(c)).len() == *old(selected) - prefix(*old(c)).len(),
))]
pub(super) fn send(c: &mut Batch, selected: &mut u64, ty: u8, flags: u8, id: u32, data: &[u8]) {
    if c.pending().is_empty() {
        c.send(ty, flags, id, data).expect("reserved output");
    } else {
        c.append(ty, flags, id, data).expect("reserved batch");
    }
    *selected += 9 + data.len() as u64;
}

#[cfg_attr(verus_only, verus_spec(
    requires old(c).entry(), 0 < id <= 2147483647, prefix(*old(c)).len() == 0, old(p).is_none(),
        offset < bytes(cmd).len() <= 16384, *old(selected) + 9 + bytes(cmd).len() - offset <= u64::MAX,
    ensures valid(*final(c), *final(p)), final(c).debt() == old(c).debt(), *final(p) == Some((cmd, offset)),
        remaining(*final(c), *final(p)) == header(0, if end { 1 } else { 0 }, id, bytes(cmd).len() - offset) + bytes(cmd).skip(offset as int),
        *final(selected) == *old(selected) + remaining(*final(c), *final(p)).len(),
        *final(selected) == *old(selected) + 9 + bytes(cmd).len() - offset,
))]
pub(super) fn data<P: Payload>(
    selected: &mut u64,
    p: &mut Chain<P>,
    id: u32,
    end: bool,
    cmd: P,
    offset: usize,
    len: usize,
) {
    let flags = if end { 1 } else { 0 };
    let head = [
        (len >> 16) as u8,
        (len >> 8) as u8,
        len as u8,
        0,
        flags,
        (id >> 24) as u8,
        (id >> 16) as u8,
        (id >> 8) as u8,
        id as u8,
    ];
    let part = Part {
        head,
        sent: 0,
        id,
        cmd,
        pos: offset,
        end: offset + len,
    };
    if p.first.is_none() {
        p.first = Some(part);
    } else {
        p.second = Some(part);
    }
    *selected += 9 + len as u64;
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Part<P> {
    head: [u8; 9],
    sent: usize,
    pub id: u32,
    pub cmd: P,
    pub pos: usize,
    pub end: usize,
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Chain<P> {
    pub first: Option<Part<P>>,
    pub second: Option<Part<P>>,
}

fn slices<P: Payload>(part: &Option<Part<P>>) -> (&[u8], &[u8]) {
    match part {
        None => (&[], &[]),
        Some(a) => (&a.head[a.sent..], &a.cmd.data()[a.pos..a.end]),
    }
}

fn size<P>(part: &Option<Part<P>>) -> usize {
    match part {
        None => 0,
        Some(a) => 9 - a.sent + (a.end - a.pos),
    }
}

// Transfer the owner only on the cut that covers its last selected byte.
fn advance<P>(part: &mut Option<Part<P>>, n: usize) -> Option<Part<P>> {
    if n == 0 {
        return None;
    }
    let a = part.as_mut().expect("over-reported write");
    let h = n.min(9 - a.sent);
    a.sent += h;
    assert!(n - h <= a.end - a.pos);
    a.pos += n - h;
    if a.pos == a.end {
        part.take()
    } else {
        None
    }
}

#[cfg_attr(verus_only, verus_spec(n => requires valid(*c, *p), ensures n == remaining(*c, *p).len()))]
pub(super) fn pending<P: Payload>(c: &Batch, p: &Chain<P>) -> usize {
    c.pending().len() + size(&p.first) + size(&p.second)
}

#[cfg_attr(verus_only, verus_spec(ok => requires valid(*c,*p),
    ensures ok == (remaining(*c,*p).len() == 0), ok ==> c.entry() && p.is_none(),
))]
pub(super) fn begin<P: Payload>(c: &Batch, p: &Chain<P>) -> bool {
    pending(c, p) == 0
}

// Only while collecting the batch, before the first transport attempt.
#[cfg_attr(verus_only, verus_spec(ok => requires valid(*c,*p), p.is_none() ==> c.entry(),
    ensures ok == (p.is_none() && prefix(*c).len() <= limit),
        ok ==> c.entry() && p.is_none() && prefix(*c).len() <= limit,
))]
pub(super) fn gather<P: Payload>(c: &Batch, p: &Chain<P>, limit: usize) -> bool {
    p.first.is_none() && p.second.is_none() && pending(c, p) <= limit
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires valid(*old(c), *old(p)),
    ensures valid(*final(c), *final(p)), final(c).debt() == old(c).debt(),
        remaining(*final(c), *final(p)).len() == 0 ==> final(c).entry() && final(p).is_none(),
        0 <= count(r) <= remaining(*old(c), *old(p)).len(),
        accepted(*final(io)) == accepted(*old(io)) + remaining(*old(c), *old(p)).take(count(r)),
        remaining(*final(c), *final(p)) == remaining(*old(c), *old(p)).skip(count(r)),
        accepted(*final(io)) + remaining(*final(c), *final(p)) == accepted(*old(io)) + remaining(*old(c), *old(p)),
        covered(*final(io)) == covered(*old(io)),
        count(r) == 0 ==> *final(p) == *old(p),
))]
pub(super) fn attempt<P: Payload, W: Transport>(
    c: &mut Batch,
    p: &mut Chain<P>,
    io: &mut W,
) -> (Result<Option<usize>, ()>, Chain<P>) {
    let prefix = c.pending();
    let result = io.write(prefix, slices(&p.first), slices(&p.second));
    let mut done = Chain {
        first: None,
        second: None,
    };
    if let Ok(Some(n)) = result {
        let header = n.min(prefix.len());
        assert!(c.advance(header));
        let first = (n - header).min(size(&p.first));
        done.first = advance(&mut p.first, first);
        done.second = advance(&mut p.second, n - header - first);
    }
    #[cfg(verus_only)]
    proof! {
        assert(remaining(*c, *p) =~= remaining(*old(c), *old(p)).skip(count(result)));
        assert(accepted(*io) + remaining(*c, *p) =~= accepted(*old(io)) + remaining(*old(c), *old(p)));
    }
    (result, done)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires selected == accepted(*old(io)).len() + pending,
        *old(flushed) == covered(*old(io)) <= accepted(*old(io)).len(),
    ensures accepted(*final(io)) == accepted(*old(io)), *final(flushed) == covered(*final(io)),
        *old(flushed) <= *final(flushed) <= selected - pending,
        r == Ok(true) ==> *final(flushed) == selected - pending && !*final(dirty),
        r != Ok(true) ==> *final(flushed) == *old(flushed) && *final(dirty) == *old(dirty),
))]
pub(super) fn flush<W: Transport>(
    io: &mut W,
    selected: u64,
    pending: usize,
    flushed: &mut u64,
    dirty: &mut bool,
) -> Result<bool, ()> {
    let result = io.flush();
    if let Ok(true) = result {
        *flushed = selected - pending as u64;
        *dirty = false;
    }
    result
}
