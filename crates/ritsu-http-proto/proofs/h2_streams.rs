#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/h2/streams/rules.rs"]
mod rules;
#[path = "../src/h2/streams/limits.rs"]
mod limits;
use rules::*;
fn main() {}

verus! {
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
