//! scripts/http-links.py projects the listener book here. One atomic word
//! operation is one step; neither the store/load fence nor Rust's destruction
//! order is proved by this projection.
#![allow(unused_imports, unused_mut, unused_variables, dead_code)]
use vstd::prelude::*;
fn main() {}

verus! {
type Peer = u64;
#[derive(Clone, Copy, PartialEq, Eq, Structural)]
enum HandlerStream { Http1(u64), Http2(u32) }
type Key = (u64, HandlerStream);

struct Tree { view: Ghost<Map<Key, Peer>> }
impl Tree {
    #[verifier::external_body]
    fn insert(&mut self, key: Key, peer: Peer) -> (old_peer: Option<Peer>)
        ensures final(self).view@ == old(self).view@.insert(key, peer),
            old_peer.is_some() == old(self).view@.dom().contains(key),
    { unimplemented!() }
    #[verifier::external_body]
    fn remove(&mut self, key: &Key)
        ensures final(self).view@ == old(self).view@.remove(*key),
    { unimplemented!() }
    fn is_empty(&self) -> bool { false }
}
struct State { sealed: bool, awaited: bool, active: Tree }
struct Shared { state: State }

const CUT: u64 = u64::MAX;
struct ConnectionEntry { connection: u64, phase: u64 }
struct Cut { entries: Ghost<Map<u64, u64>> }
impl Cut {
    #[verifier::external_body]
    fn insert(&mut self, connection: u64, phase: u64)
        ensures final(self).entries@ == old(self).entries@.insert(connection, phase),
    { unimplemented!() }
}

impl ConnectionEntry {
    fn capture(&mut self, cut: &mut Cut)
        requires old(self).phase != CUT,
        ensures final(self).phase == CUT, final(self).connection == old(self).connection,
            final(cut).entries@ == if old(self).phase & 1 != 0 {
                old(cut).entries@.insert(old(self).connection, old(self).phase)
            } else { old(cut).entries@ },
    {
        /* CAPTURE */
    }

    fn unfinished(&self) -> (reported: bool)
        ensures reported == (self.phase == CUT),
    {
        /* UNFINISHED */
    }
}

impl Shared {
    fn remove(&mut self, key: &Key)
        ensures final(self).state.active.view@ == old(self).state.active.view@.remove(*key),
            final(self).state.sealed == old(self).state.sealed,
    {
        /* REMOVE */
    }
}

struct ConnectionHandlers { entry: ConnectionEntry, shared: Shared }
impl ConnectionHandlers {
    fn announce(&mut self) -> (phase: Option<u64>)
        requires old(self).entry.phase >= CUT - 1 || old(self).entry.phase % 2 == 0,
        ensures phase.is_some() == (old(self).entry.phase < CUT - 1),
            phase.is_some() ==> phase.unwrap() == old(self).entry.phase + 1
                && final(self).entry.phase == phase.unwrap() && phase.unwrap() % 2 == 1,
    {
        /* ANNOUNCE */
    }

}

struct StreamHandlers { connection: u64, shared: Shared }
impl StreamHandlers {
    fn insert(&mut self, peer: Peer, stream: HandlerStream) -> (admitted: bool)
        requires !old(self).shared.state.active.view@.dom().contains((old(self).connection, stream)),
        ensures admitted == !old(self).shared.state.sealed,
            final(self).shared.state.sealed == old(self).shared.state.sealed,
            final(self).connection == old(self).connection,
            final(self).shared.state.active.view@ == if admitted {
                old(self).shared.state.active.view@.insert((old(self).connection, stream), peer)
            } else { old(self).shared.state.active.view@ },
    {
        /* INSERT */
    }
}

struct Registered { phase: u64 }
impl Registered {
    fn drop_handler(&self, own: &mut ConnectionEntry, other: &mut ConnectionEntry)
        requires self.phase < CUT - 1, self.phase % 2 == 1,
            old(own).phase == self.phase || old(own).phase == CUT,
        ensures final(own).phase == self.phase + 1, final(own).phase != CUT,
            final(other).phase == old(other).phase,
    {
        /* REGISTERED */
    }
}

struct ActiveHandler { key: Key, shared: Shared }
impl ActiveHandler {
    fn drop_task(&mut self)
        ensures final(self).shared.state.active.view@
            == old(self).shared.state.active.view@.remove(old(self).key),
    {
        /* ACTIVE */
    }
}
}
