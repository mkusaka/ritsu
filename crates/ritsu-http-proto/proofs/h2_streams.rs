#![feature(proc_macro_hygiene, allocator_ext)]
include!("../src/h2/streams/machine.rs");

#[path = "../src/h2/streams/input.rs"]
mod input;
use h2::frame::{Frame, Payload};
use fields::Fields;
use hpack::Decoder;

// Boundary values, not a parser. The invariant imposes no restriction on
// the next decoder result, including a protocol or compression failure.
mod hpack {
    use super::*;
    verus! {
    pub struct Decoder { pub next: Result<(Option<Fields>, Option<u64>), Error> }
    impl Decoder {
        pub fn default() -> Self { Decoder { next: Err(Error::Compression) } }
    }
    }
}
mod fields {
    use super::*;
    verus! {
    #[derive(Clone, Copy)]
    pub struct Fields {}
    pub fn decode(d: &mut hpack::Decoder, _bytes: &[u8], _trailers: bool)
        -> Result<(Option<Fields>, Option<u64>), Error> { d.next }
    }
}
pub(crate) mod h2 {
    pub mod settings { pub use super::frame::Changes; }
    pub mod frame {
        use vstd::prelude::*;
        verus! {
        pub enum Error { FrameSize, Other }
        pub struct Frame<'a> { pub stream: u32, pub flags: u8, pub len: usize, pub payload: Payload<'a> }
        pub enum Payload<'a> {
            Data(&'a [u8]), Headers(&'a [u8]), Priority, Reset(u32), Settings(Changes<'a>), SettingsAck,
            Ping([u8; 8]), GoAway(u32,u32,&'a [u8]), WindowUpdate(u32), Continuation(&'a [u8]),
            PriorityUpdate(u32,&'a [u8]), Skipped(u8), StreamError(Error),
        }
        pub struct Changes<'a> { pub pairs: Vec<(u16,u32)>, pub raw: &'a [u8] }
        pub struct Entries { pub pairs: Vec<(u16,u32)>, pub pos: usize }
        impl Changes<'_> {
            pub fn entries(self) -> (it: Entries) ensures it.pairs@ == self.pairs@, it.pos == 0 {
                Entries { pairs: self.pairs, pos: 0 }
            }
        }
        impl Entries {
            pub fn next(&mut self) -> (r: Option<(u16,u32)>)
                requires old(self).pos <= old(self).pairs.len(),
                ensures final(self).pairs@ == old(self).pairs@,
                    r.is_some() == (old(self).pos < old(self).pairs.len()),
                    r.is_some() ==> r.unwrap() == old(self).pairs@[old(self).pos as int] && final(self).pos == old(self).pos+1,
                    r.is_none() ==> final(self).pos == old(self).pos,
            {
                if self.pos == self.pairs.len() { return None; }
                let pair = self.pairs[self.pos];
                self.pos += 1;
                Some(pair)
            }
        }
        }
    }
}
#[path = "../src/h2/streams/rules.rs"]
mod rules;
#[path = "../src/h2/streams/limits.rs"]
mod limits;
use rules::*;
#[path = "../../verus-async/proofs/shared/work.rs"]
mod work;
fn main() {}

verus! {
// std allocation boundary only. Unlike reserve, reserve_exact is not in vstd.
pub assume_specification<T, A: std::alloc::Allocator>[Vec::<T,A>::reserve_exact](v: &mut Vec<T,A>, additional: usize)
    requires old(v).len() + additional <= 65536 ||
        (std::mem::size_of::<T>() == 1 && old(v).len() + additional <= isize::MAX),
    ensures final(v)@ == old(v)@;

spec fn present(v: Seq<Stream>, id: u32) -> bool {
    exists|i: int| 0 <= i < v.len() && v[i].id == id
}

spec fn total(v: Seq<Stream>, held: bool) -> int
    decreases v.len(),
{
    if v.len() == 0 { 0 } else {
        total(v.drop_last(), held) + amount(v.last(), held)
    }
}

spec fn amount(s: Stream, held: bool) -> int {
    if held { s.receive.held as int } else { s.queued as int }
}

spec fn timed(p: Progress, now: u64) -> bool { p.start <= now && p.last <= now }

spec fn entry(s: Stream, high: u32, now: u64) -> bool {
    &&& s.id % 2 == 1 && s.id <= high
    &&& s.receive.free + s.receive.held + s.receive.pending == 65535
    &&& s.receive.held <= s.received
    &&& s.queued <= 65536
    &&& -2147483647 <= s.send <= 2147483647
    &&& s.opened <= now && s.read <= now && timed(s.upload, now) && timed(s.download, now)
}

spec fn table(v: Seq<Stream>, high: u32, now: u64) -> bool {
    &&& forall|i: int| 0 <= i < v.len() ==> entry(v[i], high, now)
    &&& forall|i: int, j: int| 0 <= i < v.len() && 0 <= j < v.len() && i != j ==> v[i].id != v[j].id
}

pub closed spec fn key_id(k: Key) -> u32 { k.id }

pub closed spec fn start(s: Streams, connection: u64) -> bool {
    &&& valid(s) && s.high == 0 && s.connection == connection
    &&& s.send == 65535 && s.initial == 65535 && s.controls == 0 && !s.probe && s.live.len() == 0
    &&& s.receive.free == 65535 && s.cut.is_none() && s.peer_cut == LAST
}

spec fn indexed(v: Seq<Stream>, ix: Seq<u8>) -> bool {
    &&& v.len() == ix.len()
    &&& forall|j:int| 0 <= j < ix.len() ==> ix[j] < v.len()
    &&& forall|i:int| 0 <= i < v.len() ==> #[trigger] covered_slot(ix, i)
    &&& forall|j:int,k:int| 0 <= j < k < ix.len() ==> v[ix[j] as int].id < v[ix[k] as int].id
}

spec fn covered_slot(ix: Seq<u8>, i: int) -> bool {
    exists|j:int| 0 <= j < ix.len() && ix[j] == i
}

pub closed spec fn valid(s: Streams) -> bool {
    &&& indexed(s.live@, s.order@)
    &&& s.high <= LAST && s.dispatched <= s.high
    &&& s.live.len() + s.idle.len() <= MAX
    &&& table(s.live@, s.high, s.now)
    &&& forall|i: int| 0 <= i < s.idle.len() ==> s.high < s.idle@[i] <= LAST && s.idle@[i] % 2 == 1
    &&& s.receive.free + s.receive.held + s.receive.pending == MIB
    &&& total(s.live@, true) == s.receive.held
    &&& total(s.live@, false) == s.queued <= MIB
    &&& 0 <= s.send <= LAST && s.initial <= LAST
    &&& s.peer_cut <= LAST && (s.cut.is_some() ==> s.cut.unwrap() <= LAST)
    &&& s.controls <= 128
    &&& s.block.count <= 16 && s.block.bytes.len() <= 65536 && s.block.start <= s.now
    &&& timed(s.download, s.now)
    &&& (s.transport.is_some() ==> timed(s.transport.unwrap(), s.now))
    &&& (s.awaiting.is_some() ==> s.awaiting.unwrap() <= s.now)
    &&& valid_rates(s.rates, s.now)
}

spec fn valid_rates(rates: Rates, now: u64) -> bool {
    forall|i: int| 0 <= i < 6 ==> #[trigger] rates.0[i].at <= now
        && rates.0[i].rate <= 4096 && rates.0[i].tokens <= 1000 * rates.0[i].rate
}

proof fn input_valid(a: Streams, b: Streams)
    requires valid(a), b == (Streams { block: b.block, rates: b.rates, receive: b.receive, ..a }),
        b.receive.held == a.receive.held, b.receive.free + b.receive.held + b.receive.pending == MIB,
        b.block.count <= 16, b.block.bytes.len() <= 65536, b.block.start <= b.now,
        valid_rates(b.rates, b.now),
    ensures valid(b),
{}

pub closed spec fn stale_key(s: Streams, k: Key) -> bool {
    s.connection != k.connection || !present(s.live@, k.id)
}

pub closed spec fn clock(s: Streams) -> u64 { s.now }
pub closed spec fn slots(s: Streams) -> int { s.controls as int }
pub closed spec fn cut(s: Streams) -> u32 { if s.cut.is_some() { s.cut.unwrap() } else { LAST } }

pub closed spec fn stopped(s: Streams) -> bool { s.cut.is_some() }
pub closed spec fn dispatched(s: Streams) -> u32 { s.dispatched }

spec fn covered(s: Streams) -> bool { s.cut.is_none() || cut(s) == s.dispatched }

spec fn base(a: Streams, b: Streams) -> bool {
    &&& valid(b) && b.connection == a.connection && b.high >= a.high
    &&& b.peer_cut <= a.peer_cut && cut(b) <= cut(a)
    &&& a.dispatched <= b.dispatched
    &&& (a.cut.is_some() ==> b.cut.is_some())
    &&& (covered(a) ==> covered(b))
}

// Every surviving row has a predecessor with the stated ledger deltas.
// A disappeared row is terminal; its held suffix is returned by deletion.
// Only a queue or commit may change the output of a surviving key.
spec fn kept(a: Streams, b: Streams, except: u32) -> bool {
    forall|j: int| #![trigger b.live@[j]] 0 <= j < b.live.len() && b.live@[j].id != except ==> {
        let y = b.live@[j];
        let i = if j < a.live.len() && a.live@[j].id == y.id { j } else { a.live.len()-1 };
        &&& 0 <= i < a.live.len()
        &&& a.live@[i].id == y.id
        &&& a.live@[i].queued == y.queued && a.live@[i].ends.local == y.ends.local
    }
}

spec fn flows(a: Streams, b: Streams, id: u32, received: int, released: int, sent: int) -> bool {
    deltas(a,b,id,received,released,sent) && kept(a,b,0)
}

spec fn deltas(a: Streams, b: Streams, id: u32, received: int, released: int, sent: int) -> bool {
    &&& base(a,b) && b.high == a.high && b.initial == a.initial
    &&& b.send + sent == a.send
    &&& rows(a,b,id,received,released,sent)
}

spec fn rows(a: Streams, b: Streams, id: u32, received: int, released: int, sent: int) -> bool {
    forall|j: int| #![trigger b.live@[j]] 0 <= j < b.live.len() ==> {
        let y = b.live@[j];
        // A single swap removal can move only the former last row.
        let i = if j < a.live.len() && a.live@[j].id == y.id { j } else { a.live.len()-1 };
        0 <= i < a.live.len() && {
            let x = a.live@[i];
            &&& x.id == y.id
            &&& y.send + (if x.id == id { sent } else { 0 }) == x.send
            &&& y.received == x.received + (if x.id == id { received } else { 0 })
            &&& y.received - y.receive.held == x.received - x.receive.held + (if x.id == id { released } else { 0 })
        }
    }
}

pub closed spec fn quiet(a: Streams, b: Streams) -> bool {
    flows(a,b,0,0,0,0) && a.live@ == b.live@ && a.receive == b.receive && a.rates == b.rates
        && a.probe == b.probe
}

spec fn deletion(a: Streams, b: Streams, i: int) -> bool {
    &&& a.dispatched == b.dispatched
    &&& a.high == b.high && a.peer_cut == b.peer_cut && a.cut == b.cut && a.connection == b.connection
    &&& a.controls == b.controls && a.rates == b.rates && a.probe == b.probe && a.now == b.now
    &&& a.initial == b.initial && a.send == b.send && a.receive.free == b.receive.free
    &&& a.block == b.block && b.live.len() + 1 == a.live.len()
    &&& b.receive.pending == a.receive.pending + a.live@[i].receive.held
    &&& b.queued + a.live@[i].queued == a.queued
    &&& !present(b.live@, a.live@[i].id)
    &&& forall|j: int| 0 <= j < b.live.len() ==> b.live@[j] == a.live@[if j == i { a.live.len()-1 } else { j }]
}

spec fn closing(a: Streams, b: Streams, i: int, local: bool, remote: bool) -> bool {
    let s = a.live@[i];
    let ends = Ends { local: local || s.ends.local, remote: remote || s.ends.remote };
    &&& a.dispatched == b.dispatched
    &&& a.high == b.high && a.peer_cut == b.peer_cut && a.cut == b.cut && a.connection == b.connection
    &&& a.controls == b.controls && a.rates == b.rates && a.probe == b.probe && a.now == b.now
    &&& a.initial == b.initial && a.send == b.send && a.receive.free == b.receive.free
    &&& a.block == b.block
    &&& if ends.local && ends.remote { deletion(a,b,i) } else {
        b.live@ == a.live@.update(i, Stream { ends, ..s }) && a.receive == b.receive && a.queued == b.queued
    }
}

pub closed spec fn quiet_table(a: Streams, b: Streams) -> bool {
    a.live@ == b.live@ && a.receive == b.receive && a.queued == b.queued && a.send == b.send
}

pub closed spec fn passive(a: Streams, b: Streams, r: Result<Action,Error>) -> bool {
    &&& flows(a,b,0,0,0,0) && a.probe == b.probe && b.receive.free == a.receive.free
    &&& b.receive.pending >= a.receive.pending && b.block == a.block
    &&& match r {
        Ok(Action::Reset(id,_)) => b.controls == a.controls + 1 && !present(b.live@,id),
        Err(_) | Ok(Action::None) => a.controls == b.controls && quiet_table(a,b),
        _ => false,
    }
}

// A successful cancellation settles this key even if no read was reported.
// Other streams keep exactly their receive balances despite a swap.
pub closed spec fn cancelled(a: Streams, b: Streams, id: u32) -> bool {
    &&& !present(b.live@,id)
    &&& forall|i:int| 0 <= i < a.live.len() && #[trigger] a.live@[i].id == id ==> {
        &&& b.receive.pending == a.receive.pending + a.live@[i].receive.held
        &&& b.live.len() + 1 == a.live.len()
        &&& forall|j:int| 0 <= j < b.live.len() ==> b.live@[j] == a.live@[if j == i { a.live.len()-1 } else { j }]
    }
}

// A stream that the peer could send on if the connection had credit.
spec fn waits(s: Stream) -> bool { !s.ends.remote && s.receive.free != 0 }

// The connection window is all unread bytes, some of them here, and another waits.
spec fn holds_back(s: Streams, i: int) -> bool {
    &&& s.receive.held == MIB && s.live@[i].receive.held != 0
    &&& exists|j: int| 0 <= j < s.live.len() && j != i && waits(#[trigger] s.live@[j])
}

spec fn unread(s: Streams, i: int, now: u64, stall: u64) -> bool {
    holds_back(s, i) && now - s.live@[i].read >= stall
}

spec fn oldest_unread(s: Streams, i: int, now: u64, stall: u64) -> bool {
    &&& unread(s, i, now, stall)
    &&& forall|j: int| 0 <= j < s.live.len() && #[trigger] unread(s, j, now, stall)
        ==> s.live@[i].id <= s.live@[j].id
}

// A successful tick with such a holder cancels the oldest one, before any stall rule.
pub closed spec fn cancels_unread(a: Streams, now: u64, stall: u64, r: Result<Action,Error>) -> bool {
    forall|i: int| 0 <= i < a.live.len() && r.is_ok() && #[trigger] oldest_unread(a, i, now, stall)
        ==> r == Ok::<Action,Error>(Action::Reset(a.live@[i].id, Error::Cancel))
}

// Only the upload pace of the waiting streams changes.
spec fn restarted(a: Streams, b: Streams) -> bool {
    &&& b == (Streams { live: b.live, ..a }) && b.live.len() == a.live.len()
    &&& forall|j: int| 0 <= j < a.live.len() ==> #[trigger] b.live@[j]
        == Stream { upload: b.live@[j].upload, ..a.live@[j] }
    &&& forall|j: int| 0 <= j < a.live.len() && !waits(a.live@[j])
        ==> #[trigger] b.live@[j] == a.live@[j]
}

proof fn first_in_order(s: Streams, at: int, now: u64, stall: u64)
    requires indexed(s.live@, s.order@), 0 <= at < s.order.len(),
        unread(s, s.order@[at] as int, now, stall),
        forall|k: int| 0 <= k < at ==> !unread(s, #[trigger] s.order@[k] as int, now, stall),
    ensures oldest_unread(s, s.order@[at] as int, now, stall),
{
    assert forall|j: int| 0 <= j < s.live.len() && #[trigger] unread(s, j, now, stall)
        implies s.live@[s.order@[at] as int].id <= s.live@[j].id by {
        assert(covered_slot(s.order@, j));
        let m = choose|m: int| 0 <= m < s.order.len() && s.order@[m] == j;
        assert(m >= at);
    }
}

proof fn none_in_order(s: Streams, now: u64, stall: u64)
    requires indexed(s.live@, s.order@),
        forall|k: int| 0 <= k < s.order.len() ==> !unread(s, #[trigger] s.order@[k] as int, now, stall),
    ensures forall|i: int| 0 <= i < s.live.len() ==> !#[trigger] unread(s, i, now, stall),
{
    assert forall|i: int| 0 <= i < s.live.len() implies !#[trigger] unread(s, i, now, stall) by {
        assert(covered_slot(s.order@, i));
        let m = choose|m: int| 0 <= m < s.order.len() && s.order@[m] == i;
        assert(!unread(s, s.order@[m] as int, now, stall));
    }
}

spec fn command(a: Streams, b: Streams, k: Key) -> bool {
    &&& stale_key(a,k) ==> a == b
    &&& a.controls == b.controls && a.rates == b.rates
}

pub closed spec fn consumed(a: Streams, b: Streams, k: Key, through: u32, n: u32) -> bool {
    &&& command(a,b,k) && flows(a,b,k.id,0,n as int,0) && a.probe == b.probe
    &&& b.receive.pending == a.receive.pending + n && b.receive.held + n == a.receive.held
    &&& forall|i: int| 0 <= i < a.live.len() && #[trigger] a.live@[i].id == k.id && k.connection == a.connection ==> {
        let s = a.live@[i];
        let prefix = s.received - s.receive.held;
        n == if prefix < through <= s.received { through - prefix } else { 0 }
    }
}

pub closed spec fn due(a: Streams, key: Option<Key>, r: bool) -> bool {
    match key {
        None => r == (a.receive.free == 0 || (a.receive.pending > 0 && a.receive.pending >= a.receive.free / 2)),
        Some(k) => (stale_key(a,k) ==> !r) && forall|i: int| 0 <= i < a.live.len()
            && #[trigger] a.live@[i].id == k.id && k.connection == a.connection ==> {
                let c = a.live@[i].receive;
                r == (c.free == 0 || (c.pending > 0 && c.pending >= c.free / 2))
            },
    }
}

// Each selection is a Grant in the history, or a Quiet step with all credit intact.
pub closed spec fn coalesced(a: Streams, b: Streams, key: Option<Key>, force: bool, n: u32) -> bool {
    &&& if force || due(a,key,true) { granted(a,b,key,n) } else { a == b && quiet(a,b) && n == 0 }
    &&& match key {
        None => b.receive.pending + n == a.receive.pending && b.receive.free == a.receive.free + n
            && (a.receive.free == 0 ==> n == a.receive.pending),
        Some(k) => forall|i: int| 0 <= i < a.live.len() && #[trigger] a.live@[i].id == k.id
            && k.connection == a.connection ==> {
                let s = a.live@[i];
                &&& b.live@[i].receive.pending + n == s.receive.pending
                &&& b.live@[i].receive.free == s.receive.free + n
                &&& !s.ends.remote && s.receive.free == 0 ==> n == s.receive.pending
            },
    }
}

pub closed spec fn granted(a: Streams, b: Streams, key: Option<Key>, n: u32) -> bool {
    &&& flows(a,b,0,0,0,0) && a.probe == b.probe && a.controls == b.controls && a.rates == b.rates
    &&& match key {
        None => b.receive.free == a.receive.free + n && n == a.receive.pending && b.receive.pending == 0
            && a.live@ == b.live@,
        Some(k) => command(a,b,k) && a.receive == b.receive && (stale_key(a,k) ==> n == 0)
            && a.live.len() == b.live.len()
            && forall|i: int| 0 <= i < a.live.len() ==> {
                let s = #[trigger] a.live@[i];
                if s.id == k.id && k.connection == a.connection {
                    &&& n == (if s.ends.remote { 0 } else { s.receive.pending })
                    &&& b.live@[i].receive.free == s.receive.free + n
                    &&& b.live@[i].receive.pending + n == s.receive.pending
                } else { b.live@[i] == s }
            },
    }
}

pub closed spec fn queued(a: Streams, b: Streams, k: Key, n: u32, ok: bool) -> bool {
    &&& command(a,b,k) && deltas(a,b,0,0,0,0) && kept(a,b,k.id) && a.probe == b.probe
    &&& a.receive == b.receive
    &&& if ok { !stale_key(a,k) && b.queued == a.queued + n } else { b == a }
    &&& a.live.len() == b.live.len()
    &&& forall|i: int| 0 <= i < a.live.len() ==> {
        let s = #[trigger] a.live@[i];
        if s.id == k.id && k.connection == a.connection {
            &&& ok == (!s.ends.local && n + s.queued <= 65536 && n + a.queued <= MIB)
            &&& ok ==> b.live@[i].queued == s.queued + n && b.live@[i].id == k.id && !b.live@[i].ends.local
        } else { b.live@[i] == s }
    }
}

pub closed spec fn accepted(a: Streams, k: Key, n: u32, end: bool, ok: bool) -> bool {
    forall|i: int| 0 <= i < a.live.len() && #[trigger] a.live@[i].id == k.id && k.connection == a.connection ==> {
        let s = a.live@[i];
        ok == (!s.ends.local && n <= 16384 && n <= s.queued
            && (if end { n == s.queued } else { n != 0 })
            && (n == 0 || (n <= a.send && n <= s.send)))
    }
}

pub closed spec fn committed(a: Streams, b: Streams, k: Key, n: u32, ok: bool) -> bool {
    &&& command(a,b,k) && deltas(a,b,k.id,0,0,if ok { n as int } else { 0 }) && kept(a,b,k.id)
    &&& a.receive.free == b.receive.free && a.receive.pending <= b.receive.pending
    &&& if ok { !stale_key(a,k) && b.queued + n == a.queued && b.probe == (a.probe || n != 0) }
        else { quiet_table(a,b) && a.probe == b.probe }
}

pub closed spec fn suffix(s: Streams, k: Key, left: int) -> bool {
    k.connection == s.connection && exists|i: int| 0 <= i < s.live.len() &&
        s.live@[i].id == k.id && !s.live@[i].ends.local && s.live@[i].queued == left
}

spec fn minimum(s: Streams, x: Stream) -> int {
    let window = if s.send < x.send { s.send as int } else { x.send as int };
    let cap = if x.queued < 16384 { x.queued as int } else { 16384int };
    if window < 0 { 0 } else if window < cap { window } else { cap }
}

pub closed spec fn writable_count(s: Streams, k: Key, n: int) -> bool {
    &&& stale_key(s,k) ==> n == 0
    &&& forall|i: int| 0 <= i < s.live.len() && #[trigger] s.live@[i].id == k.id && s.connection == k.connection
        ==> n == minimum(s,s.live@[i])
}

pub closed spec fn allowance(s: Streams, k: Key) -> usize {
    if stale_key(s,k) { 0 } else {
        let i = choose|i: int| 0 <= i < s.live.len() && s.live@[i].id == k.id;
        minimum(s,s.live@[i]) as usize
    }
}

pub closed spec fn room(s: Streams, k: Key, n: int) -> bool {
    forall|i: int| 0 <= i < s.live.len() && #[trigger] s.live@[i].id == k.id ==> n <= minimum(s,s.live@[i])
}

pub closed spec fn local_end(s: Streams,k: Key) -> bool {
    stale_key(s,k) || forall|j: int| 0 <= j < s.live.len() && #[trigger] s.live@[j].id == k.id ==> s.live@[j].ends.local
}

pub closed spec fn progress(a: Streams,b: Streams,k: Key,n: u32,end: bool) -> bool {
    if end { local_end(b,k) }
    else { forall|i: int| 0 <= i < a.live.len() && #[trigger] a.live@[i].id == k.id ==>
        i < b.live.len() && b.live@[i].id == k.id && !b.live@[i].ends.local && b.live@[i].queued + n == a.live@[i].queued }
}

pub proof fn header_room(a: Streams,k: Key)
    requires valid(a), suffix(a,k,0),
    ensures 0 < key_id(k) <= 2147483647, key_id(k) % 2 == 1, room(a,k,0),
{}

pub proof fn loaded(a: Streams,b: Streams,k: Key,n: u32)
    requires valid(a), suffix(a,k,0), queued(a,b,k,n,true),
    ensures valid(b), suffix(b,k,n as int),
{
    let i = choose|i: int| 0 <= i < a.live.len() && a.live@[i].id == k.id && !a.live@[i].ends.local && a.live@[i].queued == 0;
    assert(b.live@[i].queued == n);
}

pub proof fn grant_bounds(a: Streams,b: Streams,k: Option<Key>,force: bool,n: u32)
    requires valid(a), coalesced(a,b,k,force,n),
    ensures valid(b), n <= 2147483647, n > 0 && k.is_some() ==> 0 < key_id(k.unwrap()) <= 2147483647,
{
    if n > 0 && k.is_some() {
        let i = choose|i: int| 0 <= i < a.live.len() && a.live@[i].id == k.unwrap().id;
        assert(n <= a.live@[i].receive.pending);
    }
}

pub proof fn selection(a: Streams,k: Key,left: int,n: int)
    requires valid(a), suffix(a,k,left), writable_count(a,k,n),
    ensures 0 < key_id(k) <= 2147483647, 0 <= n <= left, room(a,k,n), allowance(a,k) == n,
{
    let i = choose|i: int| 0 <= i < a.live.len() && a.live@[i].id == k.id;
    assert(n == minimum(a,a.live@[i]));
}

pub proof fn debit(a: Streams,b: Streams,k: Key,left: int,n: u32,end: bool,ok: bool)
    requires valid(a), suffix(a,k,left), room(a,k,n as int), n > 0 || end, end ==> n == left,
        committed(a,b,k,n,ok), accepted(a,k,n,end,ok), ok ==> progress(a,b,k,n,end),
    ensures ok, valid(b), !end ==> suffix(b,k,left-n),
{
    let i = choose|i: int| 0 <= i < a.live.len() && a.live@[i].id == k.id && !a.live@[i].ends.local && a.live@[i].queued == left;
    assert(n <= minimum(a,a.live@[i]));
    assert(ok);
    if !end { assert(b.live@[i].queued == left-n); }
}

fn select_suffix(s: &mut Streams, key: Key, left: u32, terminal: bool)
    requires valid(*old(s)), suffix(*old(s),key,left as int),
{
    let n = s.writable(key);
    proof { selection(*s,key,left as int,n as int); }
    let end = terminal && n == left;
    if n != 0 || end {
        let ok = s.commit(key,n,end);
        proof { debit(*old(s),*s,key,left as int,n,end,ok); }
        assert(ok && (end || suffix(*s,key,left-n)));
    }
}

pub closed spec fn codec(f: Frame) -> bool {
    match f.payload {
        Payload::Settings(c) => settings_ok(c.pairs@),
        Payload::WindowUpdate(n) => 0 < n <= LAST,
        _ => true,
    }
}

spec fn settings_ok(p: Seq<(u16,u32)>) -> bool {
    p.len() <= 32 && forall|i: int| 0 <= i < p.len() && #[trigger] p[i].0 == 4 ==> p[i].1 <= LAST
}

spec fn window(p: Seq<(u16,u32)>, n: int, initial: u32) -> u32
    decreases n,
{
    if n <= 0 { initial } else if p[n-1].0 == 4 { p[n-1].1 } else { window(p,n-1,initial) }
}

// Only locally open streams participate. On failure the prefix remains adjusted.
spec fn adjusted(a: Streams,b: Streams,n: int,value: u32) -> bool {
    &&& valid(b) && b == (Streams { live: b.live, initial: b.initial, ..a })
    &&& b.live.len() == a.live.len()
    &&& forall|j: int| #![trigger b.live@[j]] 0 <= j < a.live.len() ==> {
        let x = a.live@[j];
        let y = b.live@[j];
        &&& y == (Stream { send: y.send, ..x })
        &&& y.send == x.send + if j < n && !x.ends.local { value - a.initial } else { 0int }
    }
}

spec fn settings_result(a: Streams,b: Streams,p: Seq<(u16,u32)>,ok: bool) -> bool {
    &&& valid(b) && b == (Streams { live: b.live, initial: b.initial, ..a }) && b.live.len() == a.live.len()
    &&& if ok {
        b.initial == window(p,p.len() as int,a.initial) && adjusted(a,b,a.live.len() as int,b.initial)
    } else {
        exists|k: int, i: int| #![trigger p[k], b.live@[i]]
            0 <= k < p.len() && p[k].0 == 4 && 0 <= i < a.live.len() && b.initial == window(p,k,a.initial)
            && forall|j: int| #![trigger b.live@[j]] 0 <= j < a.live.len() ==> {
                let x = a.live@[j];
                let y = b.live@[j];
                &&& y == (Stream { send: y.send, ..x })
                &&& y.send == x.send + if x.ends.local { 0int } else { (if j < i { p[k].1 } else { b.initial }) - a.initial }
            }
    }
}

proof fn partial_settings(a: Streams, mid: Streams, b: Streams, p: Seq<(u16,u32)>, k: int)
    requires 0 <= k < p.len(), p[k].0 == 4,
        adjusted(a,mid,a.live.len() as int,mid.initial), mid.initial == window(p,k,a.initial),
        b.initial == mid.initial,
        exists|i: int| 0 <= i < mid.live.len() && adjusted(mid,b,i,p[k].1),
    ensures settings_result(a,b,p,false),
{
    let i = choose|i: int| 0 <= i < mid.live.len() && adjusted(mid,b,i,p[k].1);
    assert forall|j: int| 0 <= j < a.live.len() implies {
        let x = a.live@[j];
        let y = #[trigger] b.live@[j];
        &&& y == (Stream { send: y.send, ..x })
        &&& y.send == x.send + if x.ends.local { 0int } else { (if j < i { p[k].1 } else { b.initial }) - a.initial }
    } by { assert(mid.live@[j].id == a.live@[j].id); }
    assert(b.live@[i].id == a.live@[i].id);
}

spec fn action_slots(a: Streams, b: Streams, r: Result<Action, Error>) -> bool {
    b.controls == a.controls + match r {
        Ok(Action::Ack) | Ok(Action::Pong(_)) | Ok(Action::Reset(_,_)) => 1int,
        _ => 0int,
    }
}

spec fn bucket(cost: Cost) -> int {
    match cost {
        Cost::Reset => 0, Cost::Local => 1, Cost::Ping => 2,
        Cost::Settings => 3, Cost::Tiny => 4, Cost::Priority => 5,
    }
}

pub closed spec fn paid(a: Streams, b: Streams, i: int) -> bool {
    let x = a.rates.0[i];
    let y = b.rates.0[i];
    &&& y.at == a.now && y.rate == x.rate
    &&& y.tokens + 1000 <= 1000 * x.rate
    &&& y.tokens + 1000 <= x.tokens + (a.now - x.at) * x.rate
}

proof fn paid_twice(a: Streams, b: Streams, c: Streams, i: int)
    requires a.now == b.now, paid(a,b,i), paid(b,c,i),
    ensures paid(a,c,i),
{}

proof fn rejected_row(a: Streams, b: Streams, c: Streams, id: u32, i: Option<usize>)
    requires valid(a), valid(c), b == (Streams { controls: b.controls, rates: b.rates, ..a }),
        match i {
            Some(n) => n < b.live.len() && b.live@[n as int].id == id && deletion(b,c,n as int),
            None => c == b && !present(b.live@,id),
        },
    ensures flows(a,c,0,0,0,0), cancelled(a,c,id),
{
    if let Some(n) = i {
        assert forall|k:int| 0 <= k < a.live.len() && #[trigger] a.live@[k].id == id
            implies k == n by { assert(a.live@[n as int].id == id); }
    }
}

pub closed spec fn reset_cost(a: Streams, b: Streams, r: Result<Action, Error>) -> bool {
    &&& a.now == b.now && local(a,b,r)
    &&& forall|i: int| 0 <= i < 6 && i != 1 ==> b.rates.0[i] == a.rates.0[i]
}

pub closed spec fn local(a: Streams, b: Streams, r: Result<Action, Error>) -> bool {
    match r { Ok(Action::Reset(_,e)) if e != Error::NoError => paid(a,b,1), _ => true }
}

spec fn header(a: Streams,b: Streams,id: u32,r: Result<Action, Error>) -> bool {
    &&& base(a,b) && action_slots(a,b,r) && reset_cost(a,b,r)
    &&& a.block == b.block && a.probe == b.probe
    &&& head_result(a,b,id,r)
}

spec fn head_result(a: Streams,b: Streams,id: u32,r: Result<Action, Error>) -> bool {
    &&& a.send == b.send && a.initial == b.initial && a.receive.free == b.receive.free
    &&& match r { Ok(Action::Open(..)) | Ok(Action::NotImplemented(_)) => true, _ => kept(a,b,0) }
    &&& a.receive.pending <= b.receive.pending
    &&& match r {
        Ok(Action::Open(k,_)) | Ok(Action::NotImplemented(k)) => {
            &&& a.high < id == b.high && a.cut.is_none() && b.dispatched == id && k.id == id && k.connection == a.connection
            &&& b.live.len() == a.live.len()+1 && b.live@.drop_last() == a.live@
            &&& b.live@.last().id == id && b.live@.last().send == a.initial && b.live@.last().received == 0
            &&& b.live@.last().queued == 0 && !b.live@.last().ends.local
        },
        Ok(Action::Trailers(k)) => k.id == id && present(a.live@,id) && rows(a,b,0,0,0,0),
        Ok(Action::None) | Err(_) | Ok(Action::Reset(_,_)) => rows(a,b,0,0,0,0),
        _ => false,
    }
}

#[verifier::opaque]
spec fn data_error(s: Stream, wire: u32, size: u32, end: bool) -> Option<Error> {
    let next = s.received + size;
    if s.ends.remote { Some(Error::StreamClosed) }
    else if wire > s.receive.free { Some(Error::FlowControl) }
    else if s.declared.is_some() && (next > s.declared.unwrap() || (end && next != s.declared.unwrap())) {
        Some(Error::Protocol)
    } else if next > u32::MAX { Some(Error::Cancel) }
    else { None }
}

spec fn payload(a: Streams,b: Streams,id: u32,len: usize,body: &[u8],end: bool,r: Result<Action, Error>) -> bool {
    &&& action_slots(a,b,r) && local(a,b,r) && b.probe == a.probe
    &&& a.receive.pending <= b.receive.pending
    &&& (b.receive.free + len == a.receive.free || (r.is_err() && b.receive.free == a.receive.free))
    &&& (r.is_ok() && (!present(a.live@,id) || (body.len() == 0 && !end)) ==> paid(a,b,4))
    &&& match r {
        Ok(Action::Data(k,bytes,e)) => k.id == id && k.connection == a.connection && bytes@ == body@ && e == end
            && present(a.live@,id) && flows(a,b,id,body.len() as int,0,0),
        Ok(Action::None) | Err(_) | Ok(Action::Reset(_,_)) => flows(a,b,0,0,0,0),
        _ => false,
    }
}

// A successful frame either spends tokens or consumes the named finite
// resource (block, stream ID/end, receive window or a large grant).
spec fn cost(a: Streams,b: Streams,f: Frame,r: Result<Action,Error>) -> bool {
    let end = f.flags & 1 != 0;
    &&& local(a,b,r)
    &&& match f.payload {
        Payload::Settings(_) | Payload::SettingsAck => paid(a,b,3),
        Payload::Ping(_) => if !end && a.probe { paid(a,b,4) && !b.probe } else { paid(a,b,2) },
        Payload::Reset(_) => paid(a,b,0),
        Payload::GoAway(..) | Payload::Skipped(_) => paid(a,b,4),
        Payload::Priority | Payload::PriorityUpdate(..) | Payload::StreamError(h2::frame::Error::FrameSize) => paid(a,b,5),
        Payload::StreamError(_) => paid(a,b,4),
        Payload::WindowUpdate(n) => n >= 256 || paid(a,b,4),
        Payload::Data(bytes) => {
            &&& b.receive.free + f.len == a.receive.free
            &&& (!present(a.live@,f.stream) || (bytes.len() == 0 && !end)) ==> paid(a,b,4)
        },
        Payload::Headers(_) | Payload::Continuation(_) => fragment_cost(a,b,f),
    }
}

spec fn header_block(a: Streams, f: Frame) -> Seq<u8> {
    match f.payload {
        Payload::Headers(bytes) => bytes@,
        Payload::Continuation(bytes) => a.block.bytes@ + bytes@,
        _ => Seq::empty(),
    }
}

spec fn fragment_cost(a: Streams, b: Streams, f: Frame) -> bool {
    match f.payload {
        Payload::Headers(bytes) => {
            &&& b.block.count == 0 && b.block.bytes@ == if f.flags & 4 == 0 { bytes@ } else { Seq::<u8>::empty() }
            &&& (f.flags & 32 != 0 || (!present(a.live@,f.stream) && (f.stream <= a.high || a.cut.is_some()))) ==> paid(a,b,5)
        },
        Payload::Continuation(bytes) => b.block.count == a.block.count + 1 && b.block.bytes@ == a.block.bytes@ + bytes@,
        _ => false,
    }
}

spec fn window_result(a: Streams,b: Streams,id: u32,n: u32,r: Result<Action,Error>) -> bool {
    if r == Ok(Action::None) {
        &&& b.send == a.send + (if id == 0 { n as int } else { 0int })
        &&& a.initial == b.initial && a.high == b.high && b.live.len() == a.live.len()
        &&& forall|i: int| #![trigger b.live@[i]] 0 <= i < a.live.len() ==> {
            let x = a.live@[i];
            let y = b.live@[i];
            &&& y == (Stream { send: y.send, ..x })
            &&& y.send == x.send + (if id == x.id && !x.ends.local { n as int } else { 0int })
        }
    } else { flows(a,b,0,0,0,0) }
}

spec fn ledger(a: Streams,b: Streams,f: Frame,r: Result<Action, Error>) -> bool {
    match f.payload {
        Payload::Headers(_) | Payload::Continuation(_) => head_result(a,b,f.stream,r),
        Payload::Data(bytes) => payload(a,b,f.stream,f.len,bytes,f.flags & 1 != 0,r),
        Payload::WindowUpdate(n) => window_result(a,b,f.stream,n,r),
        Payload::Settings(c) => {
            let before = Streams { rates: b.rates, controls: b.controls, ..a };
            if r.is_ok() { settings_result(before,b,c.pairs@,true) }
            else { flows(a,b,0,0,0,0) || settings_result(before,b,c.pairs@,true) || settings_result(before,b,c.pairs@,false) }
        },
        _ => flows(a,b,0,0,0,0),
    }
}

spec fn delivery(a: Streams,b: Streams,f: Frame,r: Result<Action, Error>) -> bool {
    match r {
        Ok(Action::Open(k,_)) | Ok(Action::NotImplemented(k)) =>
            k.connection == a.connection && k.id == f.stream && a.high < k.id == b.high && a.cut.is_none() && b.dispatched == k.id,
        Ok(Action::Data(k,_,_)) => f.payload is Data && k.id == f.stream && present(a.live@,k.id),
        Ok(Action::Trailers(k)) =>
            k.id == f.stream && present(a.live@,k.id),
        _ => true,
    }
}

spec fn step(a: Streams,b: Streams,f: Frame,r: Result<Action, Error>) -> bool {
    &&& base(a,b) && action_slots(a,b,r) && delivery(a,b,f,r)
    &&& ledger(a,b,f,r)
    &&& a.receive.pending <= b.receive.pending
    &&& (!(f.payload is Data) ==> a.receive.free == b.receive.free)
    &&& (r.is_ok() ==> cost(a,b,f,r))
    &&& (b.probe ==> a.probe)
}

pub closed spec fn published(a: Streams,b: Streams,f: Frame,r: Result<(Action,Option<Fields>), Error>) -> bool {
    step(a,b,f, match r { Ok((action,_)) => Ok(action), Err(e) => Err(e) })
}

pub closed spec fn available(s: Streams) -> int { s.receive.free as int }

pub proof fn data_event(a: Streams,b: Streams,f: Frame,r: Result<(Action,Option<Fields>), Error>)
    requires published(a,b,f,r), f.payload is Data,
    ensures valid(b), r.is_ok() ==> available(b) + f.len == available(a),
        match r {
            Ok((Action::Data(k,bytes,end),_)) => key_id(k) == f.stream && bytes@ == f.payload->Data_0@
                && end == (f.flags & 1 != 0),
            _ => true,
        },
{}

pub proof fn data_input(f: Frame)
    requires f.payload is Data,
    ensures codec(f),
{}

pub closed spec fn high(s: Streams) -> u32 { s.high }

// The driver may still hold rows which the protocol has already retired.
pub proof fn admission(a: Streams,b: Streams,f: Frame,r: Result<(Action,Option<Fields>), Error>)
    requires published(a,b,f,r),
    ensures valid(b), high(a) <= high(b), match r {
        Ok((Action::Open(k,_),_)) | Ok((Action::NotImplemented(k),_)) =>
            !stopped(a) && high(a) < key_id(k) == high(b) && dispatched(b) == key_id(k),
        _ => true,
    },
{}

proof fn pushed(a: Streams, b: Streams, id: u32)
    requires valid(a), a.high < id, b.high == id, a.now == b.now, b.live.len() == a.live.len()+1,
        b.live@.drop_last() == a.live@, entry(b.live@.last(),id,b.now), b.live@.last().id == id,
        b.live@.last().receive.held == 0, b.live@.last().queued == 0,
        b.order@ == a.order@.push(a.live.len() as u8),
    ensures indexed(b.live@,b.order@), table(b.live@,id,b.now), total(b.live@,true) == a.receive.held, total(b.live@,false) == a.queued,
{
    assert forall|j: int| 0 <= j < a.live.len() implies b.live@[j] == a.live@[j] && a.live@[j].id < id by {
        assert(b.live@.drop_last()[j] == b.live@[j]);
    }
    assert(b.live@[a.live.len() as int] == b.live@.last());
    assert forall|i:int| 0 <= i < b.live.len() implies #[trigger] covered_slot(b.order@,i) by {
        if i < a.live.len() {
            assert(covered_slot(a.order@,i));
            let j = choose|j:int| 0 <= j < a.order.len() && a.order@[j] == i;
            assert(b.order@[j] == i);
        } else { assert(b.order@[i] == i); }
    }
}

proof fn connection_grant(a: Streams, before: Streams, b: Streams, f: Frame, n: u32)
    requires valid(before), before == (Streams { rates: before.rates, ..a }),
        b == (Streams { send: b.send, ..before }), b.send == a.send + n <= LAST,
        f.stream == 0, f.payload == Payload::WindowUpdate(n), n < 256 ==> paid(a,before,4),
    ensures step(a,b,f,Ok(Action::None)),
{
    connection_change(before,b);
    assert forall|i: int| 0 <= i < b.live.len() implies b.live@[i].id != 0 by {
        assert(b.live@[i].id % 2 == 1);
    }
    assert(window_result(a,b,0,n,Ok(Action::None)));
}

proof fn idle_insert(a: Streams, b: Streams, id: u32)
    requires valid(a), b == (Streams { idle: b.idle, ..a }), b.idle@ == a.idle@.push(id),
        a.idle.len() + a.live.len() < MAX, a.high < id <= LAST, id % 2 == 1,
    ensures valid(b),
{
    assert forall|i: int| 0 <= i < b.idle.len() implies b.high < b.idle@[i] <= LAST && b.idle@[i] % 2 == 1 by {
        if i < a.idle.len() { assert(b.idle@[i] == a.idle@[i]); }
        else { assert(b.idle@[i] == id); }
    }
}

proof fn connection_change(a: Streams, b: Streams)
    requires valid(a), b == (Streams { send: b.send, peer_cut: b.peer_cut, awaiting: b.awaiting, ..a }),
        a.send <= b.send <= LAST, b.peer_cut <= a.peer_cut, b.awaiting == a.awaiting || b.awaiting.is_none(),
    ensures valid(b),
{}

proof fn later(a: Streams, b: Streams)
    requires valid(a), b == (Streams { now: b.now, ..a }), a.now <= b.now,
    ensures valid(b),
{
    assert forall|i: int| 0 <= i < a.live.len() implies entry(a.live@[i], b.high, b.now) by {
        assert(entry(a.live@[i],a.high,a.now));
    }
}

proof fn summand(v: Seq<Stream>, i: int, held: bool)
    requires 0 <= i < v.len(),
    ensures amount(v[i], held) <= total(v, held), total(v, held) >= 0,
    decreases v.len(),
{
    if i < v.len()-1 {
        summand(v.drop_last(), i, held);
        assert(v.drop_last()[i] == v[i]);
    } else if v.len() > 1 {
        summand(v.drop_last(), 0, held);
    } else { reveal_with_fuel(total, 2); }
}

proof fn replace(v: Seq<Stream>, w: Seq<Stream>, i: int, held: bool)
    requires 0 <= i < v.len(), w.len() == v.len(),
        forall|j: int| 0 <= j < v.len() && j != i ==> w[j] == v[j],
    ensures total(w,held) + amount(v[i],held) == total(v,held) + amount(w[i],held),
    decreases v.len(),
{
    if i == v.len()-1 {
        assert(w.drop_last() =~= v.drop_last());
    } else {
        assert(w.last() == v.last());
        replace(v.drop_last(),w.drop_last(),i,held);
    }
}

proof fn changed(a: Streams, b: Streams, i: int)
    requires valid(a), 0 <= i < a.live.len(), b.live.len() == a.live.len(),
        forall|j: int| 0 <= j < a.live.len() && j != i ==> b.live@[j] == a.live@[j],
        entry(b.live@[i],a.high,a.now), a.live@[i].id == b.live@[i].id, a.order == b.order,
    ensures indexed(b.live@,b.order@), table(b.live@,a.high,a.now),
        total(b.live@,true) + a.live@[i].receive.held == a.receive.held + b.live@[i].receive.held,
        total(b.live@,false) + a.live@[i].queued == a.queued + b.live@[i].queued,
{
    replace(a.live@, b.live@, i, true);
    replace(a.live@, b.live@, i, false);
    assert forall|j: int| 0 <= j < a.live.len() implies #[trigger] b.live@[j].id == a.live@[j].id by {}
}

proof fn adjusted_row(a: Streams, b: Streams, i: int)
    requires valid(a), 0 <= i < a.live.len(), b.live.len() == a.live.len(),
        b == (Streams { live: b.live, ..a }),
        forall|j: int| 0 <= j < a.live.len() && j != i ==> b.live@[j] == a.live@[j],
        b.live@[i] == (Stream { send: b.live@[i].send, ..a.live@[i] }),
        -2147483647 <= b.live@[i].send <= 2147483647,
    ensures valid(b),
{ changed(a,b,i); }

proof fn removed_index(a: Streams, b: Streams, i: int, at: int, moved: int)
    requires valid(a), 0 <= i < a.live.len(), b.live.len()+1 == a.live.len(),
        forall|j: int| 0 <= j < b.live.len() ==> b.live@[j] == a.live@[if j == i { a.live.len()-1 } else { j }],
        0 <= at < a.order.len(), a.order@[at] == i,
        0 <= moved < a.order.len(), a.order@[moved] == a.live.len()-1,
        b.order@ == a.order@.update(moved,i as u8).remove(at),
    ensures indexed(b.live@,b.order@),
{
    let x = a.order@;
    let y = b.order@;
    assert forall|j:int,k:int| 0 <= j < x.len() && 0 <= k < x.len() && j != k implies x[j] != x[k] by {
        if j < k { assert(a.live@[x[j] as int].id < a.live@[x[k] as int].id); }
        else { assert(a.live@[x[k] as int].id < a.live@[x[j] as int].id); }
    }
    assert forall|j:int| 0 <= j < y.len() implies {
        let k = if j < at { j } else { j+1 };
        &&& #[trigger] y[j] < b.live.len()
        &&& b.live@[y[j] as int] == a.live@[x[k] as int]
    } by {
        let k = if j < at { j } else { j+1 };
        assert(y[j] == x.update(moved,i as u8)[k]);
        assert(x[k] != x[at]);
        if k != moved { assert(x[k] != x[moved]); }
    }
    assert forall|p:int| 0 <= p < b.live.len() implies #[trigger] covered_slot(y,p) by {
        let q = if p == i { a.live.len()-1 } else { p };
        assert(covered_slot(x,q));
        let k = choose|k:int| 0 <= k < x.len() && x[k] == q;
        let j = if k < at { k } else { k-1 };
        assert(y[j] == x.update(moved,i as u8)[k]);
        assert(y[j] == p);
    }
    assert forall|j:int,k:int| 0 <= j < k < y.len() implies b.live@[y[j] as int].id < b.live@[y[k] as int].id by {
        let l = if j < at { j } else { j+1 };
        let r = if k < at { k } else { k+1 };
        assert(a.live@[x[l] as int].id < a.live@[x[r] as int].id);
    }
}

proof fn swapped(a: Streams, b: Streams, i: int)
    requires valid(a), 0 <= i < a.live.len(), b.live.len()+1 == a.live.len(),
        forall|j: int| 0 <= j < b.live.len() ==> b.live@[j] == a.live@[if j == i { a.live.len()-1 } else { j }],
    ensures table(b.live@,a.high,a.now), !present(b.live@, a.live@[i].id),
        total(b.live@,true) + a.live@[i].receive.held == a.receive.held,
        total(b.live@,false) + a.live@[i].queued == a.queued,
{
    let v = a.live@;
    let w = b.live@;
    if i < w.len() {
        replace(v.drop_last(),w,i,true);
        replace(v.drop_last(),w,i,false);
        assert(w[i] == v.last());
    } else { assert(w =~= v.drop_last()); }
    assert forall|j: int| 0 <= j < w.len() implies w[j].id != v[i].id by {
        assert(w[j] == v[if j == i { v.len()-1 } else { j }]);
    }
    assert forall|j: int, k: int| 0 <= j < w.len() && 0 <= k < w.len() && j != k implies w[j].id != w[k].id by {
        assert(w[j] == v[if j == i { v.len()-1 } else { j }]);
        assert(w[k] == v[if k == i { v.len()-1 } else { k }]);
    }
}

// A history records postconditions of the actual API, not a second transition
// function. Tick, cancel and discard all return passive; stop, written,
// settings_written and control_sent all return quiet. Only control_sent
// retires a slot; retain that part of each public postcondition too. Queries do not mutate.
enum Call<'a> {
    Receive(Frame<'a>, Result<(Action<'a>,Option<Fields>),Error>),
    Passive(Result<Action<'a>,Error>),
    Quiet,
    Sent,
    Consume(Key,u32,u32),
    Grant(Option<Key>,u32),
    Queue(Key,u32,bool),
    Commit(Key,u32,bool,bool), // bytes, END_STREAM, accepted
}

spec fn post(a: Streams, b: Streams, call: Call) -> bool {
    match call {
        Call::Receive(f,r) => published(a,b,f,r),
        Call::Passive(r) => passive(a,b,r),
        Call::Quiet => quiet(a,b) && slots(b) == slots(a),
        Call::Sent => quiet(a,b) && slots(b) + 1 == slots(a),
        Call::Consume(k,t,n) => consumed(a,b,k,t,n),
        Call::Grant(k,n) => granted(a,b,k,n),
        Call::Queue(k,n,ok) => queued(a,b,k,n,ok),
        Call::Commit(k,n,end,ok) => committed(a,b,k,n,ok) && accepted(a,k,n,end,ok)
            && (ok ==> progress(a,b,k,n,end)),
    }
}

// Offsets are one-based. A removed row has released its entire suffix.
// Choosing an offset above the body limit expresses permanent absence.
spec fn settled(a: Streams,id: u32,through: int) -> bool {
    &&& id <= a.high
    &&& forall|i: int| 0 <= i < a.live.len() && #[trigger] a.live@[i].id == id ==>
        through <= a.live@[i].received - a.live@[i].receive.held
}

proof fn carried(a: Streams,b: Streams,id: u32,t: int,target: u32,add: int,release: int,send: int)
    requires settled(a,id,t), a.high <= b.high, rows(a,b,target,add,release,send), release >= 0,
    ensures settled(b,id,t),
{
    assert forall|j: int| 0 <= j < b.live.len() && #[trigger] b.live@[j].id == id implies
        t <= b.live@[j].received - b.live@[j].receive.held by {
        let i = if j < a.live.len() && a.live@[j].id == id { j } else { a.live.len()-1 };
        assert(0 <= i < a.live.len() && a.live@[i].id == id);
    }
}

proof fn settings_kept(a: Streams,b: Streams,p: Seq<(u16,u32)>,ok: bool)
    requires settings_result(a,b,p,ok),
    ensures b.high == a.high, b.live.len() == a.live.len(),
        forall|j: int| 0 <= j < b.live.len() ==> b.live@[j] == (Stream { send: b.live@[j].send, ..a.live@[j] }),
{
    if !ok {
        let (k,i) = choose|k: int, i: int| #![trigger p[k], b.live@[i]]
            0 <= k < p.len() && p[k].0 == 4 && 0 <= i < a.live.len() && b.initial == window(p,k,a.initial)
            && forall|j: int| #![trigger b.live@[j]] 0 <= j < a.live.len() ==> {
                let x = a.live@[j];
                let y = b.live@[j];
                &&& y == (Stream { send: y.send, ..x })
                &&& y.send == x.send + if x.ends.local { 0int } else { (if j < i { p[k].1 } else { b.initial }) - a.initial }
            };
    }
}

proof fn frame_kept(a: Streams,b: Streams,f: Frame,r: Result<Action,Error>,id: u32,t: int)
    requires step(a,b,f,r), settled(a,id,t),
    ensures settled(b,id,t),
{
    if rows(a,b,0,0,0,0) {
        carried(a,b,id,t,0,0,0,0);
    } else {
        match f.payload {
            Payload::Data(bytes) => carried(a,b,id,t,f.stream,bytes.len() as int,0,0),
            Payload::Headers(_) | Payload::Continuation(_) => {
                assert(b.live@.drop_last() == a.live@);
                assert forall|j: int| 0 <= j < b.live.len() && #[trigger] b.live@[j].id == id implies
                    t <= b.live@[j].received - b.live@[j].receive.held by {
                    if j == b.live.len()-1 { assert(b.live@[j].id > a.high); }
                    else { assert(b.live@[j] == a.live@[j]); }
                }
            },
            Payload::Settings(c) => {
                let before = Streams { rates: b.rates, controls: b.controls, ..a };
                settings_kept(before,b,c.pairs@,settings_result(before,b,c.pairs@,true));
            },
            Payload::WindowUpdate(_) => {},
            _ => {},
        }
    }
}

// Resets may remove a row. Never transfer its suffix to a replacement.
proof fn surviving_output(a: Streams,b: Streams,c: Call,k: Key,j:int)
    requires valid(a), post(a,b,c), k.id <= a.high, b.connection == k.connection,
        0 <= j < b.live.len(), b.live@[j].id == k.id,
        match c { Call::Queue(other,_,_) | Call::Commit(other,_,_,_) => other != k, _ => true },
    ensures exists|i:int| 0 <= i < a.live.len() && a.live@[i].id == k.id &&
        b.live@[j].queued == a.live@[i].queued && b.live@[j].ends.local == a.live@[i].ends.local,
{
    if let Call::Receive(f,r) = c {
        match f.payload {
            Payload::Settings(ch) => {
                if !kept(a,b,0) {
                    let before = Streams { rates: b.rates, controls: b.controls, ..a };
                    settings_kept(before,b,ch.pairs@,settings_result(before,b,ch.pairs@,true));
                }
            },
            Payload::Headers(_) | Payload::Continuation(_) => {
                if !kept(a,b,0) {
                    assert(b.live@.last().id > a.high);
                    assert(b.live@.drop_last()[j] == a.live@[j]);
                    assert(b.live@[j] == a.live@[j]);
                }
            },
            _ => {},
        }
    }
    let prev = if j < a.live.len() && a.live@[j].id == k.id { j } else { a.live.len()-1 };
    assert(a.live@[prev].id == k.id);
    assert(b.live@[j].queued == a.live@[prev].queued && b.live@[j].ends.local == a.live@[prev].ends.local);
}

proof fn suffix_step(a: Streams,b: Streams,c: Call,k: Key,left: int)
    requires valid(a), post(a,b,c), suffix(a,k,left),
        match c { Call::Queue(other,_,_) | Call::Commit(other,_,_,_) => other != k, _ => true },
    ensures stale_key(b,k) || suffix(b,k,left),
{
    if stale_key(b,k) { return; }
    let j = choose|j: int| 0 <= j < b.live.len() && b.live@[j].id == k.id;
    surviving_output(a,b,c,k,j);
    assert(b.live@[j].queued == left && !b.live@[j].ends.local);
}

spec fn opens(c: Call,id: u32) -> bool {
    match c {
        Call::Receive(_,Ok((Action::Open(k,_),_))) | Call::Receive(_,Ok((Action::NotImplemented(k),_))) => k.id == id,
        _ => false,
    }
}

spec fn delivers(c: Call,id: u32) -> bool {
    match c { Call::Receive(_,Ok((Action::Data(k,_,_),_))) => k.id == id, _ => false }
}

proof fn edge(a: Streams,b: Streams,c: Call,id: u32,t: int)
    requires valid(a), post(a,b,c),
    ensures base(a,b), settled(a,id,t) ==> settled(b,id,t),
        opens(c,id) ==> a.high < id <= b.high && a.cut.is_none() && b.dispatched == id, delivers(c,id) ==> present(a.live@,id),
{
    if settled(a,id,t) {
        match c {
            Call::Receive(f,r) => frame_kept(a,b,f,match r { Ok((act,_)) => Ok(act), Err(e) => Err(e) },id,t),
            Call::Consume(k,_,n) => carried(a,b,id,t,k.id,0,n as int,0),
            Call::Commit(k,n,_,ok) => carried(a,b,id,t,k.id,0,0,if ok { n as int } else { 0 }),
            _ => carried(a,b,id,t,0,0,0,0),
        }
    }
}

spec fn trace(states: Seq<Streams>, calls: Seq<Call>) -> bool {
    &&& states.len() == calls.len()+1
    &&& forall|i: int| 0 <= i < calls.len() ==> valid(states[i]) && post(states[i],states[i+1],#[trigger] calls[i])
}

// Count the returned actions, not calls to pay: a probe PING may pay Tiny
// and a NO_ERROR reset need not pay Local. Both still owe a control slot.
spec fn replies<'a>() -> work::Meter<Streams,Call<'a>> {
    work::Meter {
        per_find: 1, per_tick: 0, burst: 128,
        left: |s:Streams| if s.controls <= 128 { (128 - s.controls) as nat } else { 0 },
        event: |_:Streams,c:Call| if c is Sent { work::Event::Find } else { work::Event::Other },
        work: |_:Streams,c:Call| match c {
            Call::Receive(_,Ok((Action::Ack,_))) | Call::Receive(_,Ok((Action::Pong(_),_)))
            | Call::Receive(_,Ok((Action::Reset(..),_))) | Call::Passive(Ok(Action::Reset(..))) => 1,
            _ => 0,
        },
    }
}

proof fn reply_bound(states:Seq<Streams>, calls:Seq<Call>, n:nat)
    requires trace(states,calls), n <= calls.len(),
    ensures ({ let t = replies().total(states,calls,n); t.work <= t.finds + 128 }),
{
    let m = replies();
    assert forall|i:int| 0 <= i < n implies m.step(states[i],#[trigger] calls[i],states[i+1]) by {
        match calls[i] {
            Call::Receive(_,_) => {}, Call::Passive(_) => {}, Call::Sent => {}, _ => {},
        }
    }
    m.bound(states,calls,n);
}

proof fn interval(states: Seq<Streams>, calls: Seq<Call>, lo: int, hi: int, id: u32, t: int)
    requires trace(states,calls), 0 <= lo <= hi <= calls.len(),
    ensures states[lo].high <= states[hi].high, cut(states[hi]) <= cut(states[lo]),
        states[hi].peer_cut <= states[lo].peer_cut,
        states[lo].dispatched <= states[hi].dispatched,
        covered(states[lo]) ==> covered(states[hi]),
        states[lo].cut.is_some() ==> states[hi].cut.is_some(),
        settled(states[lo],id,t) ==> settled(states[hi],id,t),
    decreases hi-lo,
{
    if hi > lo {
        interval(states,calls,lo,hi-1,id,t);
        edge(states[hi-1],states[hi],calls[hi-1],id,t);
    }
}

// A terminal commit either removes the key or closes its local half. The
// latter can still need a cleanup reset, but never another reply selection.
proof fn one_end(states:Seq<Streams>, calls:Seq<Call>, i:int, j:int, k:Key, n:u32)
    requires trace(states,calls), 0 <= i < j <= calls.len(), calls[i] == Call::Commit(k,n,true,true),
    ensures local_end(states[j],k), k.id <= states[j].high, !suffix(states[j],k,0),
        j < calls.len() ==> match calls[j] {
            Call::Commit(key,_,_,ok) | Call::Queue(key,_,ok) => key == k ==> !ok,
            _ => true,
        },
    decreases j-i,
{
    let a = states[j-1];
    let b = states[j];
    let c = calls[j-1];
    edge(a,b,c,k.id,0);
    if j == i+1 {
        assert(present(a.live@,k.id));
    } else {
        one_end(states,calls,i,j-1,k,n);
        assert forall|p:int| 0 <= p < b.live.len() && #[trigger] b.live@[p].id == k.id && b.connection == k.connection
            implies b.live@[p].ends.local by {
            match c {
                Call::Commit(other,_,_,_) if other == k => {},
                Call::Queue(other,_,_) if other == k => {},
                _ => surviving_output(a,b,c,k,p),
            }
        }
    }
    if j < calls.len() && !stale_key(b,k) {
        let p = choose|p:int| 0 <= p < b.live.len() && b.live@[p].id == k.id;
        assert(b.live@[p].ends.local);
    }
}

proof fn shutdown(states: Seq<Streams>, calls: Seq<Call>, i: int, j: int, id: u32)
    requires trace(states,calls), states[0].cut.is_none(), 0 <= i < j <= calls.len(), states[j].cut.is_some(),
    ensures opens(calls[i],id) ==> id <= cut(states[j]),
        j < calls.len() ==> !opens(calls[j],id),
        states[i].cut.is_some() ==> cut(states[i]) == cut(states[j]),
{
    edge(states[i],states[i+1],calls[i],id,0);
    interval(states,calls,i+1,j,id,0);
    interval(states,calls,0,i,id,0);
    interval(states,calls,i,j,id,0);
    if j < calls.len() { edge(states[j],states[j+1],calls[j],id,0); }
}

proof fn no_replay(states: Seq<Streams>, calls: Seq<Call>, i: int, j: int, id: u32)
    requires trace(states,calls), 0 <= i <= j < calls.len(),
    ensures i < j && opens(calls[i],id) ==> !opens(calls[j],id),
        id <= states[i].high && !present(states[i].live@,id) ==>
            !present(states[j].live@,id) && !delivers(calls[j],id) && !opens(calls[j],id),
{
    edge(states[i],states[i+1],calls[i],id,4294967296);
    edge(states[j],states[j+1],calls[j],id,4294967296);
    if i < j { interval(states,calls,i+1,j,id,4294967296); }
    if id <= states[i].high && !present(states[i].live@,id) {
        assert(settled(states[i],id,4294967296));
        assert(settled(states[j],id,4294967296));
        if present(states[j].live@,id) {
            let k = choose|k: int| 0 <= k < states[j].live.len() && states[j].live@[k].id == id;
            assert(states[j].live@[k].received <= u32::MAX);
        }
    }
}

// Count wire charges, not the unpadded slice. Failure before debit is the
// only exception; a later failure (e.g. no reset slot) still counts the frame.
spec fn wire(a: Streams, b: Streams, c: Call) -> int {
    match c {
        Call::Receive(f,r) if f.payload is Data =>
            if r.is_err() && a.receive.free == b.receive.free { 0 } else { f.len as int },
        _ => 0,
    }
}

// Measure returns independently at pending, adding back exactly the grant
// selected from that counter. The initial pending reserve is not a release.
spec fn returned(a: Streams,b: Streams,c: Call) -> int {
    b.receive.pending - a.receive.pending + match c {
        Call::Grant(None,n) => n as int,
        _ => 0int,
    }
}

proof fn credit_step(a: Streams,b: Streams,c: Call)
    requires valid(a), post(a,b,c),
    ensures 0 <= returned(a,b,c), 0 <= wire(a,b,c),
        b.receive.held + returned(a,b,c) == a.receive.held + wire(a,b,c),
{
    edge(a,b,c,0,0);
    match c {
        Call::Receive(f,r) => {
            if f.payload is Data {
                assert(b.receive.free + wire(a,b,c) == a.receive.free);
            } else { assert(b.receive.free == a.receive.free); }
        },
        Call::Grant(k,n) => { if k.is_none() { assert(b.receive.pending == 0 && n == a.receive.pending); } },
        _ => { assert(b.receive.free == a.receive.free); },
    }
}

spec fn cumulative(s: Seq<Streams>, calls: Seq<Call>, n: int, charges: bool) -> int
    decreases n,
{
    if n <= 0 { 0 } else {
        cumulative(s,calls,n-1,charges) + if charges { wire(s[n-1],s[n],calls[n-1]) }
            else { returned(s[n-1],s[n],calls[n-1]) }
    }
}

// At every cut each charged byte is either returned once or still owned by
// one live unread suffix. In particular, no outstanding debt at retirement.
proof fn exactly_once(s: Seq<Streams>, calls: Seq<Call>, n: int)
    requires trace(s,calls), start(s[0],s[0].connection), 0 <= n <= calls.len(),
    ensures valid(s[n]), 0 <= cumulative(s,calls,n,false) <= cumulative(s,calls,n,true),
        cumulative(s,calls,n,true) == cumulative(s,calls,n,false) + total(s[n].live@,true),
        s[n].live.len() == 0 ==> cumulative(s,calls,n,true) == cumulative(s,calls,n,false),
    decreases n,
{
    if n > 0 {
        exactly_once(s,calls,n-1);
        credit_step(s[n-1],s[n],calls[n-1]);
        edge(s[n-1],s[n],calls[n-1],0,0);
    }
}

// A nonzero return releases exactly the previously held prefix through t.
// Later DATA can extend the suffix, but cannot make any of that prefix held.
proof fn receipt(a: Streams, b: Streams, k: Key, t: u32, n: u32)
    requires valid(a), consumed(a,b,k,t,n), n > 0,
    ensures !settled(a,k.id,t as int), settled(b,k.id,t as int),
        b.receive.pending == a.receive.pending + n,
{
    assert(!stale_key(a,k));
    let i = choose|i: int| 0 <= i < a.live.len() && a.live@[i].id == k.id;
    assert(a.live@[i].received - a.live@[i].receive.held + n == t);
    assert forall|j: int| 0 <= j < b.live.len() && #[trigger] b.live@[j].id == k.id implies
        t <= b.live@[j].received - b.live@[j].receive.held by {
        let p = if j < a.live.len() && a.live@[j].id == k.id { j } else { a.live.len()-1 };
        assert(0 <= p < a.live.len() && a.live@[p].id == k.id);
        assert(p == i);
    }
}

proof fn no_second_release(states: Seq<Streams>,calls: Seq<Call>,i: int,j: int,k: Key,t: u32,n: u32,m: u32)
    requires trace(states,calls), 0 <= i < j < calls.len(),
        calls[i] == Call::Consume(k,t,n), n > 0, calls[j] == Call::Consume(k,t,m),
    ensures m == 0,
{
    receipt(states[i],states[i+1],k,t,n);
    interval(states,calls,i+1,j,k.id,t as int);
    if m > 0 { receipt(states[j],states[j+1],k,t,m); }
}

// Count successful charges to any one bucket, even across failed attempts
// and arbitrary interleavings with all other classes.
fn budget(mut rates: limits::Rates, events: &[(limits::Cost, u64)], k: usize, start: u64) -> (paid: usize)
    requires k < 6,
        forall|j: int| 0 <= j < 6 ==> #[trigger] rates.0[j].at <= start
            && rates.0[j].rate <= 4096 && rates.0[j].tokens <= 1000 * rates.0[j].rate,
        forall|j: int| 0 <= j < events.len() ==> #[trigger] events[j].1 >= start
            && (j > 0 ==> events[j].1 >= events[j-1].1),
    ensures events.len() == 0 ==> paid == 0,
        events.len() > 0 ==> 1000 * paid <= (1000 + events@.last().1 - start) * rates.0[k as int].rate,
{
    let ghost rate = rates.0[k as int].rate;
    let mut i = 0usize;
    let mut paid = 0usize;
    let mut now = start;
    while i < events.len()
        invariant i <= events.len(), paid <= i, k < 6, start <= now,
            now == if i == 0 { start } else { events[i-1].1 },
            forall|j: int| 0 <= j < events.len() ==> #[trigger] events[j].1 >= start
                && (j > 0 ==> events[j].1 >= events[j-1].1),
            forall|j: int| 0 <= j < 6 ==> #[trigger] rates.0[j].at <= now
                && rates.0[j].rate <= 4096 && rates.0[j].tokens <= 1000 * rates.0[j].rate,
            rates.0[k as int].rate == rate,
            paid == 0 || (rates.0[k as int].at >= start &&
                1000 * paid + rates.0[k as int].tokens <= (1000 + rates.0[k as int].at - start) * rate),
        decreases events.len() - i,
    {
        let (cost, t) = events[i];
        assert(t >= now);
        now = t;
        let ghost before = rates.0[k as int];
        assert(before.at <= now);
        let ghost prior = rates;
        let result = rates.pay(cost, now);
        assert forall|j: int| 0 <= j < 6 implies #[trigger] rates.0[j].at <= now
            && rates.0[j].rate <= 4096 && rates.0[j].tokens <= 1000 * rates.0[j].rate by {
            assert(prior.0[j].at <= now);
        }
        assert(rates.0[k as int].at <= now);
        assert(rates.0[k as int].rate == rate);
        assert((1000 + before.at - start) * rate + (now - before.at) * rate
            == (1000 + now - start) * rate) by (nonlinear_arith);
        assert(1000 * rate <= (1000 + now - start) * rate) by (nonlinear_arith)
            requires now >= start;
        if cost as usize == k && result.is_ok() {
            paid += 1;
        }
        i += 1;
    }
    let ghost at = rates.0[k as int].at;
    assert(at <= now);
    assert((1000 + at - start) * rate <= (1000 + now - start) * rate) by (nonlinear_arith)
        requires at <= now;
    assert(0 <= (1000 + now - start) * rate) by (nonlinear_arith) requires start <= now;
    paid
}

// Any number of intervening claims can only raise the high-water mark.
fn retired(mut high: u32, retired_id: u32, candidate: u32, epoch: u64)
    requires retired_id <= high,
{
    if claim(&mut high, candidate) {
        let accepted = matches(epoch, candidate, epoch, retired_id);
        assert(!accepted);
    }
    let reopened = claim(&mut high, retired_id);
    assert(!reopened);
}

fn round_trip(mut conn: Credit, mut stream: Credit, wire: u32, body: u32, before: u32, through: u32)
    requires conn.free + conn.held + conn.pending <= 2147483647,
        stream.free + stream.held + stream.pending <= 2147483647,
        stream.held <= conn.held, stream.held <= before, before + body <= u32::MAX,
        body <= wire <= conn.free, wire <= stream.free,
{
    let ghost a = conn;
    let ghost b = stream;
    charge(&mut conn, wire, body);
    charge(&mut stream, wire, body);
    let received = before + body;
    let n = release_count(received, stream.held, through);
    release(&mut conn, n);
    release(&mut stream, n);
    let again = release_count(received, stream.held, through);
    assert(again == 0);
    assert(conn.held + n == a.held + body && stream.held + n == b.held + body);
    let x = grant(&mut conn);
    let y = grant(&mut stream);
    assert(conn.free + conn.held == a.free + a.held + a.pending);
    assert(stream.free + stream.held == b.free + b.held + b.pending);
    assert(x + body == a.pending + wire + n && y + body == b.pending + wire + n);
}

#[cfg(h2_withhold)]
fn withhold(mut s: Streams)
    requires valid(s), s.receive.free == 0, s.receive.pending == 1,
{
    let n = s.grant_coalesced(None, false);
    assert(n == 0);
}
#[cfg(h2_lost_credit)]
#[verifier::spinoff_prover]
fn lost_credit(mut s: Streams)
    requires valid(s), s.receive.free >= 4, s.receive.pending == 1,
{
    let _ = s.grant_coalesced(None, false);
    let ghost pending = s.receive.pending;
    assert(pending == 1);
    // The deferred octet comes back, so the last claim must fail.
    let next = s.grant_coalesced(None, true);
    assert(next == pending);
    assert(next == 0);
}
#[cfg(h2_no_padding)]
fn no_padding() {
    let mut c = Credit { free: 10, held: 0, pending: 0 };
    charge(&mut c, 5, 3);
    assert(c.free == 7);
}
#[cfg(h2_double_release)]
fn double_release() {
    let n = release_count(10, 7, 8);
    let replay = release_count(10, 7 - n, 8);
    assert(replay == 5);
}
#[cfg(h2_stale)]
fn stale() {
    let accepted = matches(1, 3, 1, 1);
    assert(accepted);
}
}
