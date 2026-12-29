//! One irrevocable selection, transport attempt or flush. The codec owns
//! the prefix; only the final DATA suffix can live outside it.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
pub(super) uninterp spec fn prefix<C>(c: C) -> Seq<u8>;
pub(super) uninterp spec fn bytes<P>(p: P) -> Seq<u8>;
pub(super) uninterp spec fn accepted<W>(w: W) -> Seq<u8>;
pub(super) uninterp spec fn covered<W>(w: W) -> int;
pub(super) uninterp spec fn header(ty: u8, flags: u8, id: u32, n: int) -> Seq<u8>;

pub(super) open spec fn tail<P>(p: Option<(P, usize)>) -> Seq<u8> {
    match p { None => Seq::empty(), Some((cmd, pos)) => bytes(cmd).skip(pos as int) }
}
pub(super) open spec fn valid<C, P>(c: C, p: Option<(P, usize)>) -> bool {
    &&& prefix(c).len() <= 16393
    &&& match p { None => true, Some((cmd, pos)) => pos < bytes(cmd).len() <= 16384 && prefix(c).len() <= 9 }
}
pub(super) open spec fn remaining<C, P>(c: C, p: Option<(P, usize)>) -> Seq<u8> {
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
pub(super) trait Batch: Sized {
    #[cfg_attr(verus_only, verus_spec(b => ensures b@ == prefix(*self)))]
    fn pending(&self) -> &[u8];

    #[cfg_attr(verus_only, verus_spec(ok => ensures
        ok == (n <= prefix(*old(self)).len()),
        ok ==> prefix(*final(self)) == prefix(*old(self)).skip(n as int),
    ))]
    fn advance(&mut self, n: usize) -> bool;

    #[cfg_attr(verus_only, verus_spec(ensures
        header(ty, flags, id, data.len() as int).len() == 9,
        prefix(*final(self)) == prefix(*old(self)) + header(ty, flags, id, data.len() as int) + data@,
    ))]
    fn encode(&mut self, ty: u8, flags: u8, id: u32, data: &[u8]);

    #[cfg_attr(verus_only, verus_spec(requires prefix(*old(self)).len() == 0,
        ensures prefix(*final(self)) == header(0, if end { 1 } else { 0 }, id, len as int),
            prefix(*final(self)).len() == 9,
    ))]
    fn data_header(&mut self, id: u32, end: bool, len: usize);
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Transport: Sized {
    #[cfg_attr(verus_only, verus_spec(r => ensures
        0 <= count(r) <= first.len() + second.len(),
        accepted(*final(self)) == accepted(*old(self)) + (first@ + second@).take(count(r)),
        covered(*final(self)) == covered(*old(self)),
    ))]
    fn write(&mut self, first: &[u8], second: &[u8]) -> Result<Option<usize>, ()>;

    #[cfg_attr(verus_only, verus_spec(r => ensures
        accepted(*final(self)) == accepted(*old(self)),
        covered(*final(self)) == if r == Ok(true) { accepted(*old(self)).len() as int } else { covered(*old(self)) },
    ))]
    fn flush(&mut self) -> Result<bool, ()>;
}

#[cfg_attr(verus_only, verus_spec(
    requires prefix(*old(c)).len() + data.len() <= 16384,
        *old(selected) + 9 + data.len() <= u64::MAX,
    ensures prefix(*final(c)).len() <= 16393,
        prefix(*final(c)) == prefix(*old(c)) + header(ty, flags, id, data.len() as int) + data@,
        *final(selected) == *old(selected) + 9 + data.len(),
        *final(selected) - prefix(*final(c)).len() == *old(selected) - prefix(*old(c)).len(),
))]
pub(super) fn send<C: Batch>(
    c: &mut C,
    selected: &mut u64,
    ty: u8,
    flags: u8,
    id: u32,
    data: &[u8],
) {
    c.encode(ty, flags, id, data);
    *selected += 9 + data.len() as u64;
}

#[cfg_attr(verus_only, verus_spec(
    requires prefix(*old(c)).len() == 0, old(p).is_none(),
        offset < bytes(cmd).len() <= 16384, *old(selected) + 9 + bytes(cmd).len() - offset <= u64::MAX,
    ensures valid(*final(c), *final(p)), *final(p) == Some((cmd, offset)),
        remaining(*final(c), *final(p)) == header(0, if end { 1 } else { 0 }, id, bytes(cmd).len() - offset) + bytes(cmd).skip(offset as int),
        *final(selected) == *old(selected) + remaining(*final(c), *final(p)).len(),
        *final(selected) == *old(selected) + 9 + bytes(cmd).len() - offset,
))]
pub(super) fn data<C: Batch, P: Payload>(
    c: &mut C,
    selected: &mut u64,
    p: &mut Option<(P, usize)>,
    id: u32,
    end: bool,
    cmd: P,
    offset: usize,
) {
    let len = cmd.data().len() - offset;
    c.data_header(id, end, len);
    *selected += 9 + len as u64;
    *p = Some((cmd, offset));
}

#[cfg_attr(verus_only, verus_spec(n => requires valid(*c, *p), ensures n == remaining(*c, *p).len()))]
pub(super) fn pending<C: Batch, P: Payload>(c: &C, p: &Option<(P, usize)>) -> usize {
    c.pending().len()
        + match p {
            Some((cmd, pos)) => cmd.data().len() - *pos,
            None => 0,
        }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires valid(*old(c), *old(p)),
    ensures valid(*final(c), *final(p)),
        0 <= count(r) <= remaining(*old(c), *old(p)).len(),
        accepted(*final(io)) == accepted(*old(io)) + remaining(*old(c), *old(p)).take(count(r)),
        remaining(*final(c), *final(p)) == remaining(*old(c), *old(p)).skip(count(r)),
        accepted(*final(io)) + remaining(*final(c), *final(p)) == accepted(*old(io)) + remaining(*old(c), *old(p)),
        covered(*final(io)) == covered(*old(io)),
        count(r) == 0 ==> *final(p) == *old(p),
))]
pub(super) fn attempt<C: Batch, P: Payload, W: Transport>(
    c: &mut C,
    p: &mut Option<(P, usize)>,
    io: &mut W,
) -> Result<Option<usize>, ()> {
    let first = c.pending();
    let second: &[u8] = match p.as_ref() {
        Some((cmd, pos)) => &cmd.data()[*pos..],
        None => &[],
    };
    let result = io.write(first, second);
    if let Ok(Some(n)) = result {
        let header = n.min(first.len());
        assert!(c.advance(header));
        if n > header {
            let (cmd, pos) = p.as_mut().expect("over-reported write");
            assert!(n - header <= cmd.data().len() - *pos);
            *pos += n - header;
            if *pos == cmd.data().len() {
                *p = None;
            }
        }
    }
    #[cfg(verus_only)]
    proof! {
        assert(remaining(*c, *p) =~= remaining(*old(c), *old(p)).skip(count(result)));
        assert(accepted(*io) + remaining(*c, *p) =~= accepted(*old(io)) + remaining(*old(c), *old(p)));
    }
    result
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
