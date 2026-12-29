#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/h2/streams/rules.rs"]
mod rules;
use rules::*;
fn main() {}

verus! {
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
