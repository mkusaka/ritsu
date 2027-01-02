//! One irrevocable selection, transport attempt or flush. The codec owns
//! the prefix; two DATA frames can follow it without copying their bodies.
#![deny(clippy::cast_possible_truncation, clippy::unwrap_used)]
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

pub(super) open spec fn tail<P>(p: Option<Part<P>>) -> Seq<u8> {
    match p { None => Seq::empty(), Some(a) => a.head@.skip(a.sent as int)
        + bytes(a.cmd).subrange(a.pos as int, a.end as int) }
}
pub(super) open spec fn bounded<P>(p: Option<Part<P>>) -> bool {
    match p { None => true, Some(a) => a.sent <= 9 && a.pos < a.end <= bytes(a.cmd).len() <= 16384 }
}
pub(super) open spec fn empty<P>(p: Chain<P>) -> bool {
    p.first.is_none() && p.second.is_none()
}
pub(super) open spec fn valid<P>(c: Batch, p: Chain<P>) -> bool {
    &&& c.writing() && prefix(c).len() <= 16393
    &&& bounded(p.first) && bounded(p.second)
}
pub(super) open spec fn remaining<P>(c: Batch, p: Chain<P>) -> Seq<u8> {
    prefix(c) + tail(p.first) + tail(p.second)
}
// Each slot has one owner until the cut covering its end. Only the returned
// owner can refund the command, or resume it when the grant was partial.
pub(super) open spec fn transfer<P>(before: Option<Part<P>>, after: Option<Part<P>>,
    done: Option<Part<P>>, accepted: int) -> bool {
    &&& done.is_some() == (before.is_some() && accepted >= tail(before).len())
    &&& after.is_some() == (before.is_some() && !done.is_some())
    &&& before.is_some() ==> {
        let a = before.unwrap();
        let b = if done.is_some() { done.unwrap() } else { after.unwrap() };
        &&& b.cmd == a.cmd && b.id == a.id && b.end == a.end && b.head == a.head
        &&& done.is_some() ==> b.sent == 9 && b.pos == b.end
    }
}
proof fn split(x: Seq<u8>, y: Seq<u8>, n: int, i: int)
    requires 0 <= n <= x.len() + y.len(), i == if n <= x.len() { n } else { x.len() as int },
    ensures x.skip(i) + y.skip(n-i) == (x+y).skip(n),
{
    assert(x.skip(i) + y.skip(n-i) =~= (x+y).skip(n));
}
proof fn conserve(prior: Seq<u8>, offer: Seq<u8>, n: int)
    requires 0 <= n <= offer.len(),
    ensures prior + offer.take(n) + offer.skip(n) == prior + offer,
{
    assert(prior + offer.take(n) + offer.skip(n) =~= prior + offer);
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
    #[cfg_attr(verus_only, verus_spec(r =>
        requires v[2]@.len() == 0 ==> v[1]@.len() == 0, v[4]@.len() == 0 ==> v[3]@.len() == 0,
        ensures
        0 <= count(r) <= v[0].len() + v[1].len() + v[2].len() + v[3].len() + v[4].len(),
        accepted(*final(self)) == accepted(*old(self)) + (v[0]@ + (v[1]@ + v[2]@) + (v[3]@ + v[4]@)).take(count(r)),
        covered(*final(self)) == covered(*old(self)),
    ))]
    fn write(&mut self, v: [&[u8]; 5]) -> Result<Option<usize>, ()>;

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
#[expect(
    clippy::expect_used,
    reason = "send's verified entry and shape preconditions certify the reserved frame and batch"
)]
pub(super) fn send(c: &mut Batch, selected: &mut u64, ty: u8, flags: u8, id: u32, data: &[u8]) {
    if c.pending().is_empty() {
        c.send(ty, flags, id, data).expect("reserved output");
    } else {
        c.append(ty, flags, id, data).expect("reserved batch");
    }
    *selected += 9 + data.len() as u64;
}

#[cfg_attr(verus_only, verus_spec(
    requires 0 < id <= 2147483647, old(p).second.is_none(), bounded(old(p).first),
        0 < len, offset + len <= bytes(cmd).len() <= 16384, *old(selected) + 9 + len <= u64::MAX,
    ensures bounded(final(p).first), bounded(final(p).second),
        *final(selected) == *old(selected) + 9 + len,
        old(p).first.is_some() ==> final(p).first == old(p).first,
        final(p).first.is_some(), final(p).second.is_some() == old(p).first.is_some(),
        ({
            let a = if old(p).first.is_some() { final(p).second.unwrap() } else { final(p).first.unwrap() };
            &&& a.cmd == cmd && a.pos == offset && a.end == offset + len && a.id == id && a.sent == 0
            &&& a.head@ == header(0, if end { 1 } else { 0 }, id, len as int)
        }),
        tail(final(p).first) + tail(final(p).second) == tail(old(p).first) + header(0, if end { 1 } else { 0 }, id, len as int)
            + bytes(cmd).subrange(offset as int, offset + len),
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
    #[expect(
        clippy::cast_possible_truncation,
        reason = "data proves the emitted header equals wire_header byte for byte"
    )]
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
    #[cfg(verus_only)]
    proof! {
        reveal(crate::wire_header);
        assert((len >> 16) as u8 == ((len as u32) >> 16) as u8 && (len >> 8) as u8 == ((len as u32) >> 8) as u8) by(bit_vector);
        assert(head@ =~= header(0, flags, id, len as int));
    }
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
    #[cfg(verus_only)]
    proof! {
        assert(tail(p.first) + tail(p.second) =~= tail(old(p).first) + head@ + bytes(cmd).subrange(offset as int, offset + len));
    }
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Part<P> {
    pub head: [u8; 9],
    pub sent: usize,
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

#[cfg_attr(verus_only, verus_spec(r => requires bounded(*part), ensures r.0@ + r.1@ == tail(*part),
    r.1@.len() == 0 ==> r.0@.len() == 0))]
fn slices<P: Payload>(part: &Option<Part<P>>) -> (&[u8], &[u8]) {
    match part {
        None => (&[], &[]),
        Some(a) => (&a.head[a.sent..], &a.cmd.data()[a.pos..a.end]),
    }
}

#[cfg_attr(verus_only, verus_spec(n => requires bounded(*part), ensures n == tail(*part).len() <= 16393))]
fn size<P>(part: &Option<Part<P>>) -> usize {
    match part {
        None => 0,
        Some(a) => 9 - a.sent + (a.end - a.pos),
    }
}

// Count the allocation, not the remainder of the granted range.
#[cfg_attr(verus_only, verus_spec(n =>
    requires bounded(p.first), bounded(p.second),
    ensures n <= 32768, n ==
        (if p.first.is_some() && p.first.unwrap().id == id { bytes(p.first.unwrap().cmd).len() } else { 0nat }) +
        (if p.second.is_some() && p.second.unwrap().id == id { bytes(p.second.unwrap().cmd).len() } else { 0nat }),
))]
pub(super) fn held<P: Payload>(p: &Chain<P>, id: u32) -> usize {
    let mut n = 0;
    if let Some(a) = &p.first {
        if a.id == id {
            n += a.cmd.data().len();
        }
    }
    if let Some(b) = &p.second {
        if b.id == id {
            n += b.cmd.data().len();
        }
    }
    n
}

// Transfer the owner only on the cut that covers its last selected byte.
#[cfg_attr(verus_only, verus_spec(r =>
    requires bounded(*old(part)), n <= tail(*old(part)).len(),
    ensures bounded(*final(part)), transfer(*old(part), *final(part), r, n as int),
        tail(*final(part)) == tail(*old(part)).skip(n as int), n == 0 ==> *final(part) == *old(part),
))]
fn advance<P>(part: &mut Option<Part<P>>, n: usize) -> Option<Part<P>> {
    if n == 0 {
        return None;
    }
    #[expect(
        clippy::expect_used,
        reason = "advance's verified tail bound rules out None when n > 0"
    )]
    let a = part.as_mut().expect("over-reported write");
    let h = n.min(9 - a.sent);
    a.sent += h;
    assert!(n - h <= a.end - a.pos);
    a.pos += n - h;
    let done = if a.pos == a.end { part.take() } else { None };
    #[cfg(verus_only)]
    proof! {
        assert(transfer(*old(part), *part, done, n as int));
        assert(tail(*part) =~= tail(*old(part)).skip(n as int));
    }
    done
}

// Return active space only for a whole command. Falling out of scope
// releases its charge; a window fragment instead returns the same owner.
#[cfg_attr(verus_only, verus_spec(r =>
    requires done.is_some() ==> done.unwrap().pos == done.unwrap().end <= bytes(done.unwrap().cmd).len() <= 16384,
    ensures r.is_some() == done.is_some(), done.is_some() ==> {
        let a = done.unwrap();
        let n = bytes(a.cmd).len();
        &&& r.unwrap().0 == a.id
        &&& r.unwrap().1 == if a.end == n { n } else { 0nat }
        &&& r.unwrap().2 == if a.end == n { None } else { Some(a.cmd) }
    },
))]
pub(super) fn finish<P: Payload>(done: Option<Part<P>>) -> Option<(u32, usize, Option<P>)> {
    let a = done?;
    let n = a.cmd.data().len();
    if a.end == n {
        Some((a.id, n, None))
    } else {
        Some((a.id, 0, Some(a.cmd)))
    }
}

#[cfg_attr(verus_only, verus_spec(n => requires valid(*c, *p), ensures n == remaining(*c, *p).len() <= 49179))]
pub(super) fn pending<P: Payload>(c: &Batch, p: &Chain<P>) -> usize {
    c.pending().len() + size(&p.first) + size(&p.second)
}

#[cfg_attr(verus_only, verus_spec(ok => requires valid(*c,*p),
    ensures ok == (remaining(*c,*p).len() == 0), ok ==> c.entry() && empty(*p),
))]
pub(super) fn begin<P: Payload>(c: &Batch, p: &Chain<P>) -> bool {
    pending(c, p) == 0
}

// Only while collecting the batch, before the first transport attempt.
#[cfg_attr(verus_only, verus_spec(ok => requires valid(*c,*p), empty(*p) ==> c.entry(),
    ensures ok == (empty(*p) && prefix(*c).len() <= limit),
        ok ==> c.entry() && empty(*p) && prefix(*c).len() <= limit,
))]
pub(super) fn gather<P: Payload>(c: &Batch, p: &Chain<P>, limit: usize) -> bool {
    p.first.is_none() && p.second.is_none() && pending(c, p) <= limit
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires valid(*old(c), *old(p)),
    ensures valid(*final(c), *final(p)), final(c).debt() == old(c).debt(),
        remaining(*final(c), *final(p)).len() == 0 ==> final(c).entry() && empty(*final(p)),
        0 <= count(r.0) <= remaining(*old(c), *old(p)).len(),
        accepted(*final(io)) == accepted(*old(io)) + remaining(*old(c), *old(p)).take(count(r.0)),
        remaining(*final(c), *final(p)) == remaining(*old(c), *old(p)).skip(count(r.0)),
        transfer(old(p).first, final(p).first, r.1.first, count(r.0) - prefix(*old(c)).len()),
        transfer(old(p).second, final(p).second, r.1.second, count(r.0) - prefix(*old(c)).len() - tail(old(p).first).len()),
        accepted(*final(io)) + remaining(*final(c), *final(p)) == accepted(*old(io)) + remaining(*old(c), *old(p)),
        covered(*final(io)) == covered(*old(io)),
        count(r.0) == 0 ==> *final(p) == *old(p),
))]
pub(super) fn attempt<P: Payload, W: Transport>(
    c: &mut Batch,
    p: &mut Chain<P>,
    io: &mut W,
) -> (Result<Option<usize>, ()>, Chain<P>) {
    let prefix = c.pending();
    let (h1, a) = slices(&p.first);
    let (h2, b) = slices(&p.second);
    let result = io.write([prefix, h1, a, h2, b]);
    #[cfg(verus_only)]
    proof! {
        assert(accepted(*io) == accepted(*old(io)) + remaining(*old(c),*old(p)).take(count(result)));
    }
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
        #[cfg(verus_only)]
        proof! {
            let x = old(c).suffix();
            let y = tail(old(p).first);
            let z = tail(old(p).second);
            split(x,y,header+first,header as int);
            split(x+y,z,n as int,header+first);
            assert(remaining(*c,*p) == remaining(*old(c),*old(p)).skip(n as int));
        }
    }
    #[cfg(verus_only)]
    proof! {
        assert(remaining(*c, *p) == remaining(*old(c), *old(p)).skip(count(result)));
        conserve(accepted(*old(io)), remaining(*old(c),*old(p)), count(result));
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
