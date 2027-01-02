//! scripts/http-links.py puts the handler book of the listener here. The lock is
//! an exclusive reference and the ordered tree is a map. What Rust destroys
//! before a value's Drop runs is not proved: the source cuts of the script pin
//! the declaration orders.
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
    // range(first..=last).next() over the HTTP/1 identities of one connection.
    #[verifier::external_body]
    fn first_http1(&self, connection: u64) -> (r: Option<Key>)
        ensures match r {
            Some(k) => self.view@.dom().contains(k) && k.0 == connection && k.1 is Http1,
            None => forall|n: u64| !self.view@.dom().contains((connection, HandlerStream::Http1(n))),
        },
    { unimplemented!() }
}
struct State { sealed: bool, awaited: bool, active: Tree }
struct Shared { state: State }

// The identities that a handler of this connection and number holds.
spec fn own(connection: u64, n: u64) -> Key { (connection, HandlerStream::Http1(n)) }

impl Shared {
    fn remove(&mut self, key: &Key)
        ensures final(self).state.active.view@ == old(self).state.active.view@.remove(*key),
            final(self).state.sealed == old(self).state.sealed,
    {
        /* REMOVE */
    }
}

struct ConnectionHandlers { connection: u64, requests: u64, shared: Shared }
impl ConnectionHandlers {
    fn insert(&mut self, peer: Peer, stream: HandlerStream) -> (admitted: bool)
        requires !old(self).shared.state.active.view@.dom().contains((old(self).connection, stream)),
        ensures admitted == !old(self).shared.state.sealed,
            final(self).shared.state.sealed == old(self).shared.state.sealed,
            final(self).connection == old(self).connection,
            final(self).shared.state.active.view@ == if admitted {
                old(self).shared.state.active.view@.insert((old(self).connection, stream), peer)
            } else {
                old(self).shared.state.active.view@
            },
    {
        /* INSERT */
    }

    // The connection's own future is gone. Only its HTTP/1 entries go.
    #[verifier::exec_allows_no_decreases_clause]
    fn drop_entry(&mut self)
        requires old(self).requests == 0 ==> forall|n: u64|
            !old(self).shared.state.active.view@.dom().contains(own(old(self).connection, n)),
        ensures forall|n: u64|
                !final(self).shared.state.active.view@.dom().contains(own(old(self).connection, n)),
            forall|k: Key| (k.0 != old(self).connection || !(k.1 is Http1)) ==>
                (#[trigger] final(self).shared.state.active.view@.dom().contains(k)
                    == old(self).shared.state.active.view@.dom().contains(k)),
    {
        /* CONNECTION */
    }
}

struct Registered(u64);
impl Registered {
    // Removes its own identity under the connection that the thread polls, and
    // nothing else: never that of a handler which is still there.
    fn drop_handler(&mut self, current: Option<&mut ConnectionHandlers>, panicking: bool)
        ensures current.is_some() ==> forall|k: Key|
            k != own(old(current.unwrap()).connection, old(self).0) ==>
                (#[trigger] final(current.unwrap()).shared.state.active.view@.dom().contains(k)
                    == old(current.unwrap()).shared.state.active.view@.dom().contains(k)),
            current.is_some() && old(self).0 == 0 ==>
                final(current.unwrap()).shared.state.active.view@
                    == old(current.unwrap()).shared.state.active.view@,
            current.is_some() && old(self).0 != 0 ==> !final(current.unwrap()).shared.state.active
                .view@.dom().contains(own(old(current.unwrap()).connection, old(self).0)),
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
