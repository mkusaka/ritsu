//! Bind each protocol debit or grant to its one irrevocable wire selection.
use super::output::*;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
pub(super) uninterp spec fn id<K>(k: K) -> u32;
pub(super) uninterp spec fn debits<S, K>(s: S) -> Seq<(K, u32, bool)>;
pub(super) uninterp spec fn grants<S, K>(s: S) -> Seq<(Option<K>, u32)>;
pub(super) uninterp spec fn headers<P>(p: P) -> bool;
pub(super) uninterp spec fn terminal<P>(p: P) -> bool;

pub(super) open spec fn fits<P>(p: P, pos: usize, n: usize, pending: nat) -> bool {
    &&& n > 0 || (terminal(p) && bytes(p).len() == 0)
    &&& pending + n <= 16384
    &&& !headers(p) && pos + n == bytes(p).len() && n >= 256 ==> pending == 0
}

pub(super) open spec fn frame<P, K>(p: P, pos: usize, k: K, n: usize) -> Seq<u8> {
    let end = terminal(p) && pos + n == bytes(p).len();
    let flags: u8 = if headers(p) { if end { 5 } else { 4 } } else if end { 1 } else { 0 };
    header(if headers(p) { 1 } else { 0 }, flags, id(k), n as int)
        + bytes(p).subrange(pos as int, pos + n)
}
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Command: Payload {
    #[cfg_attr(verus_only, verus_spec(r => ensures r == headers(*self)))]
    fn headers(&self) -> bool;
    #[cfg_attr(verus_only, verus_spec(r => ensures r == terminal(*self)))]
    fn end(&self) -> bool;
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Flow<K: Copy>: Sized {
    #[cfg_attr(verus_only, verus_spec(r => ensures r == id(key)))]
    fn stream(key: K) -> u32;

    #[cfg_attr(verus_only, verus_spec(ok => ensures
        grants::<Self,K>(*final(self)) == grants::<Self,K>(*old(self)),
        debits::<Self,K>(*final(self)) == if ok { debits::<Self,K>(*old(self)).push((key,n,end)) } else { debits::<Self,K>(*old(self)) },
    ))]
    fn commit(&mut self, key: K, n: u32, end: bool) -> bool;

    #[cfg_attr(verus_only, verus_spec(n => ensures
        debits::<Self,K>(*final(self)) == debits::<Self,K>(*old(self)),
        grants::<Self,K>(*final(self)) == if n > 0 { grants::<Self,K>(*old(self)).push((key,n)) } else { grants::<Self,K>(*old(self)) },
    ))]
    fn grant(&mut self, key: Option<K>, force: bool) -> u32;
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires old(cmd).is_some(), old(p).is_none(), valid(*old(c), *old(p)),
        bytes(old(cmd).unwrap()).len() <= 16384,
        *old(pos) + choice.1 <= bytes(old(cmd).unwrap()).len(),
        headers(old(cmd).unwrap()) ==> *old(pos) == 0 && choice.1 == bytes(old(cmd).unwrap()).len(),
        *old(selected) + 9 + choice.1 <= u64::MAX,
    ensures valid(*final(c), *final(p)),
        grants::<S,K>(*final(s)) == grants::<S,K>(*old(s)),
        debits::<S,K>(*final(s)) == match r {
            Ok(Some(end)) if !headers(old(cmd).unwrap()) || end => debits::<S,K>(*old(s)).push((
                choice.0, if headers(old(cmd).unwrap()) { 0 } else { choice.1 as u32 }, end)),
            _ => debits::<S,K>(*old(s)),
        },
        r.is_ok() && r.unwrap().is_some() ==> *final(pos) == if final(cmd).is_none() { 0 } else { *old(pos) + choice.1 },
        ({
            let a = old(cmd).unwrap();
            let n = choice.1;
            let k = choice.0;
            let done = *old(pos) + n == bytes(a).len();
            let end = done && terminal(a);
            let ok = r == Ok(Some(end));
            &&& (r == Ok(None)) == !fits(a, *old(pos), n, prefix(*old(c)).len())
            &&& r.is_err() || r == Ok(None) || ok
            &&& if ok {
                &&& remaining(*final(c), *final(p)) == prefix(*old(c)) + frame(a, *old(pos), k, n)
                &&& *final(selected) == *old(selected) + 9 + n
                &&& *final(selected) - remaining(*final(c), *final(p)).len() == *old(selected) - prefix(*old(c)).len()
                &&& *final(cmd) == if done { None } else { Some(a) }
            } else {
                &&& *final(cmd) == *old(cmd) && *final(pos) == *old(pos)
                &&& *final(c) == *old(c) && *final(p) == *old(p) && *final(selected) == *old(selected)
            }
        }),
))]
pub(super) fn select<C: Batch, P: Command, K: Copy, S: Flow<K>>(
    c: &mut C,
    p: &mut Option<(P, usize)>,
    selected: &mut u64,
    s: &mut S,
    choice: (K, usize),
    cmd: &mut Option<P>,
    pos: &mut usize,
) -> Result<Option<bool>, ()> {
    let (key, n) = choice;
    let current = cmd.as_ref().unwrap();
    let headers = current.headers();
    let done = *pos + n == current.data().len();
    let chain = done && !headers && n >= 256;
    if (n == 0 && !(current.end() && current.data().is_empty()))
        || (chain && pending(c, p) != 0)
        || pending(c, p) + n > 16384
    {
        return Ok(None);
    }
    let end = done && current.end();
    if (!headers || end) && !s.commit(key, if headers { 0 } else { n as u32 }, end) {
        return Err(());
    }
    let id = S::stream(key);
    if chain {
        data(c, selected, p, id, end, cmd.take().unwrap(), *pos);
    } else {
        let ty = if headers { 1u8 } else { 0u8 };
        let flags = 4 * ty + if end { 1 } else { 0 };
        send(c, selected, ty, flags, id, &current.data()[*pos..*pos + n]);
    }
    if done {
        *cmd = None;
        *pos = 0;
    } else {
        *pos += n;
    }
    Ok(Some(end))
}

#[cfg_attr(verus_only, verus_spec(sent =>
    requires prefix(*old(c)).len() + 4 <= 16384, *old(selected) + 13 <= u64::MAX,
    ensures debits::<S,K>(*final(s)) == debits::<S,K>(*old(s)),
        if sent {
            let last = grants::<S,K>(*final(s)).last();
            let stream = if key.is_some() { id(key.unwrap()) } else { 0u32 };
            &&& grants::<S,K>(*final(s)) == grants::<S,K>(*old(s)).push(last)
            &&& last.0 == key && last.1 > 0
            &&& prefix(*final(c)) == prefix(*old(c)) + header(8, 0, stream, 4) + seq![
                (last.1 >> 24) as u8, (last.1 >> 16) as u8, (last.1 >> 8) as u8, last.1 as u8]
            &&& *final(selected) == *old(selected) + 13
        } else {
            &&& grants::<S,K>(*final(s)) == grants::<S,K>(*old(s))
            &&& *final(c) == *old(c) && *final(selected) == *old(selected)
        },
))]
pub(super) fn grant<C: Batch, K: Copy, S: Flow<K>>(
    c: &mut C,
    selected: &mut u64,
    s: &mut S,
    key: Option<K>,
    force: bool,
) -> bool {
    let n = s.grant(key, force);
    if n == 0 {
        return false;
    }
    let stream = match key {
        Some(k) => S::stream(k),
        None => 0,
    };
    let increment = [(n >> 24) as u8, (n >> 16) as u8, (n >> 8) as u8, n as u8];
    send(c, selected, 8, 0, stream, &increment);
    true
}
