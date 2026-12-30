//! Locked registration and detachment; delivery runs after unlocking.
#[cfg(verus_only)]
use vstd::prelude::*;

#[derive(Clone, Copy)]
#[cfg_attr(verus_only, verus_verify)]
pub(crate) enum Side {
    Read,
    Write,
}

pub(super) type Pair<W> = (Option<W>, Option<W>);

#[cfg_attr(verus_only, verus_spec(out => ensures match side {
    Side::Read => out == old(pair).0 && *final(pair) == (Some(w), old(pair).1),
    Side::Write => out == old(pair).1 && *final(pair) == (old(pair).0, Some(w)),
}))]
pub(super) fn register<W>(pair: &mut Pair<W>, side: Side, w: W) -> Option<W> {
    let slot = match side {
        Side::Read => &mut pair.0,
        Side::Write => &mut pair.1,
    };
    let old = slot.take();
    *slot = Some(w);
    old
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == *old(pair), *final(pair) == (None, None)))]
pub(super) fn detach<W>(pair: &mut Pair<W>) -> Pair<W> {
    (pair.0.take(), pair.1.take())
}

#[cfg(verus_only)]
verus! {
pub(super) uninterp spec fn calls<D, W>(d: D) -> Seq<W>;
pub(super) open spec fn owed<W>(w: Option<W>) -> Seq<W> {
    match w { Some(task) => seq![task], None => seq![] }
}
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Dispatch<W>: Sized {
    #[cfg_attr(verus_only, verus_spec(ensures calls::<Self,W>(*final(self)) == calls::<Self,W>(*old(self)).push(w)))]
    fn send(&mut self, w: W);
}

#[cfg_attr(verus_only, verus_spec(ensures calls::<D,W>(*final(d)) == calls::<D,W>(*old(d)) + match running {
    Some(Side::Read) => owed(pair.1),
    Some(Side::Write) => owed(pair.0),
    None => owed(pair.0) + owed(pair.1),
}))]
pub(super) fn deliver<W, D: Dispatch<W>>(pair: Pair<W>, running: Option<Side>, d: &mut D) {
    if !matches!(running, Some(Side::Read)) {
        if let Some(reader) = pair.0 {
            d.send(reader);
        }
    }
    if !matches!(running, Some(Side::Write)) {
        if let Some(writer) = pair.1 {
            d.send(writer);
        }
    }
}
