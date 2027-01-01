//! scripts/http-links.py puts the pool decisions of production here. The stream,
//! the connector and the peer are models.
#![allow(unused_imports, unused_mut, unused_variables, dead_code)]
#![feature(proc_macro_hygiene)]
#[path = "crates/ritsu-http/src/idle_steps.rs"]
mod idle_steps;
#[path = "crates/ritsu-http/src/pool_steps.rs"]
mod pool_steps;
use idle_steps::take_reusable;
use pool_steps::{prepare, retry_body};
use vstd::prelude::*;
fn main() {}

verus! {
// Scheme, host and port. The TLS settings are those of the one connector of the pool.
type Origin = u64;
#[derive(Debug)]
struct Error;
struct Failed { error: Error, unanswered: bool }
struct Checked { idle: bool }
impl Checked {
    fn is_idle(&self) -> (r: bool) ensures r == self.idle { self.idle }
}
struct Body { bytes: u64 }
impl Body {
    #[verifier::external_body]
    fn replay(&self) -> Option<Body> { unimplemented!() }
}
struct Url { origin: Origin }
impl Url {
    fn origin(&self) -> (r: Origin) ensures r == self.origin { self.origin }
}
// A connection with the origin it was opened for. `clean` is what
// ClientConnection::is_reusable would say now.
struct Pooled { opened_for: Ghost<Origin>, clean: Ghost<bool> }
impl Pooled {
    #[verifier::external_body]
    fn is_reusable(&self) -> (r: bool) ensures r == self.clean@ { unimplemented!() }
    #[verifier::external_body]
    fn relax(&mut self) ensures *final(self) == *old(self) { unimplemented!() }
    // Idle only for a clean connection without input. An error closes it.
    #[verifier::external_body]
    fn check_idle(&mut self) -> (r: Result<Checked, Error>)
        ensures final(self).opened_for == old(self).opened_for,
            r.is_ok() && r.unwrap().idle ==> old(self).clean@ && final(self).clean@,
    { unimplemented!() }
    // The only way to send a request over a pooled connection.
    #[verifier::external_body]
    fn attempt(&mut self, checked: Checked, origin: Origin, body: Body) -> (r: Result<u16, Failed>)
        requires checked.idle, old(self).opened_for@ == origin, old(self).clean@,
        ensures final(self).opened_for == old(self).opened_for,
    { unimplemented!() }
    #[verifier::external_body]
    fn send(&mut self, body: Body) -> (r: Result<u16, Error>)
        ensures final(self).opened_for == old(self).opened_for,
    { unimplemented!() }
}
struct Pool { idle: Ghost<nat> }
impl Pool {
    // The queue of one origin holds what was put under it. The source cuts of
    // scripts/http-links.py pin the map lookups of take, put and eviction.
    #[verifier::external_body]
    fn take(&mut self, origin: Origin) -> (r: Option<Pooled>)
        ensures match r {
            Some(p) => p.opened_for@ == origin && final(self).idle@ + 1 == old(self).idle@,
            None => true,
        },
    { unimplemented!() }
    #[verifier::external_body]
    fn put(&mut self, origin: Origin, pooled: Pooled)
        requires pooled.opened_for@ == origin, pooled.clean@,
    { unimplemented!() }
}
struct Connector;
impl Connector {
    #[verifier::external_body]
    fn connect(&self, origin: Origin) -> (r: Result<Pooled, Error>)
        ensures r.is_ok() ==> r.unwrap().opened_for@ == origin,
    { unimplemented!() }
}
// A stream of Tokio as FromTokio sees it. Its own poll may answer from an old record.
struct Foreign { socket: bool, duplex: bool, input: bool, woken: bool }
enum Poll { Ready, Pending }
enum Recv { Count(usize), WouldBlock, Interrupted, Failed }
impl Foreign {
    // WouldBlock of a non-blocking receive means that nothing waits.
    #[verifier::external_body]
    fn receive(&self) -> (r: Recv) ensures r is WouldBlock ==> !self.input { unimplemented!() }
    fn wake(&mut self)
        ensures final(self).woken, final(self).input == old(self).input,
            final(self).socket == old(self).socket, final(self).duplex == old(self).duplex,
    { self.woken = true; }
}
// A duplex stream looks into its buffer in every poll.
spec fn honest(s: Foreign, result: Poll) -> bool { s.duplex && result is Pending ==> !s.input }

fn look_at(stream: &mut Foreign) -> (out: Poll)
    requires !old(stream).socket && old(stream).duplex ==> !old(stream).input,
    ensures final(stream).input == old(stream).input,
        out is Pending && !final(stream).woken ==> !final(stream).input,
{
    if stream.socket {
        return match stream.receive() {
            /* ARMS */
        };
    }
    /* UNKNOWN */
}
// What the probe takes from one poll under coop::look.
fn pending_look(stream: &mut Foreign, result: Poll, looks: bool) -> (out: Poll)
    requires honest(*old(stream), result), !old(stream).woken,
    ensures looks && out is Pending && !final(stream).woken ==> !final(stream).input,
{
    /* PENDING */
}

struct Response { url: Url, head: u16, pooled: Option<Pooled>, pool: Pool }
// What a response must carry so that its drop returns the connection to its own queue.
spec fn matched(r: Response) -> bool {
    r.pooled.is_some() && r.pooled.unwrap().opened_for@ == r.url.origin
}
fn answered(url: &Url, head: u16, pooled: Pooled) -> (r: Response)
    requires pooled.opened_for@ == url.origin,
    ensures matched(r), r.url.origin == url.origin,
{
    Response { url: Url { origin: url.origin }, head, pooled: Some(pooled), pool: Pool { idle: Ghost(0) } }
}

fn exchange(pool: &mut Pool, connector: &Connector, url: &Url, idempotent: bool, mut body: Body)
    -> (r: Result<Response, Error>)
    ensures r.is_ok() ==> matched(r.unwrap()) && r.unwrap().url.origin == url.origin,
{
    let origin = url.origin();
    loop
        invariant origin == url.origin,
        decreases pool.idle@,
    {
        let Some(mut pooled) = pool.take(origin) else { break; };
        /* REUSE */
    }
    /* OPEN */
}

impl Response {
    fn release(&mut self)
        requires matched(*old(self)) || old(self).pooled.is_none(),
        ensures final(self).pooled.is_none(),
    {
        /* DROP */
    }
}
}
