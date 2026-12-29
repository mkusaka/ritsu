#![feature(proc_macro_hygiene)]
include!("../src/h2/streams/machine.rs");

mod hpack {
    use vstd::prelude::*;
    verus! {
    pub struct Decoder {}
    impl Decoder {
        pub fn default() -> Self { Decoder {} }
    }
    }
}
#[path = "../src/h2/streams/rules.rs"]
mod rules;
#[path = "../src/h2/streams/limits.rs"]
mod limits;
use rules::*;
fn main() {}

verus! {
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
    &&& s.receive.held <= s.received <= MIB
    &&& s.queued <= 65536
    &&& -2147483647 <= s.send <= 2147483647
    &&& s.opened <= now && timed(s.upload, now) && timed(s.download, now)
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

pub closed spec fn valid(s: Streams) -> bool {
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
    &&& forall|i: int| 0 <= i < 6 ==> #[trigger] s.rates.0[i].at <= s.now
        && s.rates.0[i].rate <= 4096 && s.rates.0[i].tokens <= 1000 * s.rates.0[i].rate
}

pub closed spec fn stale_key(s: Streams, k: Key) -> bool {
    s.connection != k.connection || !present(s.live@, k.id)
}

pub closed spec fn clock(s: Streams) -> u64 { s.now }
pub closed spec fn slots(s: Streams) -> int { s.controls as int }
pub closed spec fn cut(s: Streams) -> u32 { if s.cut.is_some() { s.cut.unwrap() } else { LAST } }

spec fn base(a: Streams, b: Streams) -> bool {
    &&& valid(b) && b.connection == a.connection && b.high >= a.high
    &&& b.peer_cut <= a.peer_cut && cut(b) <= cut(a)
    &&& (a.cut.is_some() ==> b.cut.is_some())
}

// Every surviving row has a predecessor with the stated ledger deltas.
// A disappeared row is terminal; its held suffix is returned by deletion.
spec fn flows(a: Streams, b: Streams, id: u32, received: int, released: int, sent: int) -> bool {
    &&& base(a,b) && b.high == a.high && b.initial == a.initial
    &&& b.send + sent == a.send
    &&& forall|j: int| #![trigger b.live@[j]] 0 <= j < b.live.len() ==> {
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
    &&& a.high == b.high && a.peer_cut == b.peer_cut && a.cut == b.cut && a.connection == b.connection
    &&& a.controls == b.controls && a.rates == b.rates && a.probe == b.probe && a.now == b.now
    &&& a.initial == b.initial && a.send == b.send && a.receive.free == b.receive.free
    &&& b.live.len() + 1 == a.live.len()
    &&& b.receive.pending == a.receive.pending + a.live@[i].receive.held
    &&& b.queued + a.live@[i].queued == a.queued
    &&& !present(b.live@, a.live@[i].id)
    &&& forall|j: int| 0 <= j < b.live.len() ==> b.live@[j] == a.live@[if j == i { a.live.len()-1 } else { j }]
}

spec fn closing(a: Streams, b: Streams, i: int, local: bool, remote: bool) -> bool {
    let s = a.live@[i];
    let ends = Ends { local: local || s.ends.local, remote: remote || s.ends.remote };
    &&& a.high == b.high && a.peer_cut == b.peer_cut && a.cut == b.cut && a.connection == b.connection
    &&& a.controls == b.controls && a.rates == b.rates && a.probe == b.probe && a.now == b.now
    &&& a.initial == b.initial && a.send == b.send && a.receive.free == b.receive.free
    &&& if ends.local && ends.remote { deletion(a,b,i) } else {
        b.live@ == a.live@.update(i, Stream { ends, ..s }) && a.receive == b.receive && a.queued == b.queued
    }
}

pub closed spec fn quiet_table(a: Streams, b: Streams) -> bool {
    a.live@ == b.live@ && a.receive == b.receive && a.queued == b.queued && a.send == b.send
}

pub closed spec fn passive(a: Streams, b: Streams, r: Result<Action,Error>) -> bool {
    &&& flows(a,b,0,0,0,0) && a.probe == b.probe && b.receive.free == a.receive.free
    &&& b.receive.pending >= a.receive.pending
    &&& match r {
        Ok(Action::Reset(id,_)) => b.controls == a.controls + 1 && !present(b.live@,id),
        Err(_) | Ok(Action::None) => a.controls == b.controls && quiet_table(a,b),
        _ => false,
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

pub closed spec fn granted(a: Streams, b: Streams, key: Option<Key>, n: u32) -> bool {
    &&& flows(a,b,0,0,0,0) && a.probe == b.probe && a.controls == b.controls && a.rates == b.rates
    &&& match key {
        None => b.receive.free == a.receive.free + n && n == a.receive.pending && b.receive.pending == 0,
        Some(k) => command(a,b,k) && a.receive == b.receive && (stale_key(a,k) ==> n == 0)
            && forall|i: int| 0 <= i < a.live.len() && a.live@[i].id == k.id && k.connection == a.connection ==>
                b.live@[i].receive.free == a.live@[i].receive.free + n && b.live@[i].receive.pending + n == a.live@[i].receive.pending,
    }
}

pub closed spec fn queued(a: Streams, b: Streams, k: Key, n: u32, ok: bool) -> bool {
    &&& command(a,b,k) && flows(a,b,0,0,0,0) && a.probe == b.probe
    &&& if ok { !stale_key(a,k) && b.queued == a.queued + n } else { b == a }
}

pub closed spec fn committed(a: Streams, b: Streams, k: Key, n: u32, ok: bool) -> bool {
    &&& command(a,b,k) && flows(a,b,k.id,0,0,if ok { n as int } else { 0 })
    &&& if ok { !stale_key(a,k) && b.queued + n == a.queued && b.probe == (a.probe || n != 0) }
        else { quiet_table(a,b) && a.probe == b.probe }
}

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
        entry(b.live@[i],a.high,a.now), a.live@[i].id == b.live@[i].id,
    ensures table(b.live@,a.high,a.now),
        total(b.live@,true) + a.live@[i].receive.held == a.receive.held + b.live@[i].receive.held,
        total(b.live@,false) + a.live@[i].queued == a.queued + b.live@[i].queued,
{
    replace(a.live@, b.live@, i, true);
    replace(a.live@, b.live@, i, false);
    assert forall|j: int| 0 <= j < a.live.len() implies #[trigger] b.live@[j].id == a.live@[j].id by {}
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
