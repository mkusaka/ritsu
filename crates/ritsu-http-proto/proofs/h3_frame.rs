#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/h3/mod.rs"]
pub mod h3;
fn main() {}

verus! {
pub open spec fn span(s: Seq<u8>) -> int {
    if s[0] < 64 { 1 } else if s[0] < 128 { 2 } else if s[0] < 192 { 4 } else { 8 }
}
pub open spec fn ready(s: Seq<u8>) -> bool { s.len() > 0 && span(s) <= s.len() }
pub open spec fn tail(s: Seq<u8>) -> Seq<u8> { s.skip(span(s)) }
pub open spec fn fold(s: Seq<u8>) -> int decreases s.len() {
    if s.len() <= 1 { (s[0] as int) % 64 } else { fold(s.drop_last()) * 256 + s.last() }
}
pub open spec fn value(s: Seq<u8>) -> int { fold(s.take(span(s))) }
pub open spec fn cap(k: int) -> int decreases k {
    if k <= 1 { 64 } else { 256 * cap(k-1) }
}
proof fn cap_bound(i: int) requires 1 <= i <= 8 ensures cap(i) <= 4611686018427387904 {
    reveal_with_fuel(cap, 8);
    assert(i == 1 || i == 2 || i == 3 || i == 4 || i == 5 || i == 6 || i == 7 || i == 8);
}
pub open spec fn digits(n: int, k: int, tag: int) -> Seq<u8> decreases k {
    if k <= 1 { seq![(64 * tag + n) as u8] }
    else { digits(n / 256, k-1, tag).push((n % 256) as u8) }
}
pub open spec fn wire(n: u64) -> Seq<u8> {
    if n < 64 { digits(n as int, 1, 0) }
    else if n < 16384 { digits(n as int, 2, 1) }
    else if n < 1073741824 { digits(n as int, 4, 2) }
    else { digits(n as int, 8, 3) }
}
proof fn inverse(n: int, k: int, tag: int)
    requires 1 <= k <= 8, 0 <= tag <= 3, 0 <= n < cap(k),
    ensures ({ let d = digits(n,k,tag); d.len() == k && fold(d) == n && d[0]/64 == tag }),
    decreases k,
{
    let d = digits(n,k,tag);
    if k == 1 {
        assert(d[0] == tag * 64 + n);
    } else {
        inverse(n/256, k-1, tag);
        assert(d.drop_last() =~= digits(n/256,k-1,tag));
        assert(d.last() == n%256);
    }
}
proof fn integer_roundtrip(n: u64, rest: Seq<u8>)
    requires n <= h3::varint::MAX,
    ensures ready(wire(n)+rest), value(wire(n)+rest) == n, tail(wire(n)+rest) == rest,
        1 <= wire(n).len() <= 8,
{
    reveal_with_fuel(cap, 8);
    if n < 64 { inverse(n as int,1,0); }
    else if n < 16384 { inverse(n as int,2,1); }
    else if n < 1073741824 { inverse(n as int,4,2); }
    else { inverse(n as int,8,3); }
    let s = wire(n) + rest;
    assert(span(s) == wire(n).len());
    assert(s.take(span(s)) =~= wire(n));
    assert(tail(s) =~= rest);
}
}
