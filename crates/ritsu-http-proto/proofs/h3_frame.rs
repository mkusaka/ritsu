#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/h3/mod.rs"]
pub mod h3;
use h3::Error;
#[path = "specs/h3.rs"]
mod rules;
pub use rules::*;
#[path = "specs/h3_trace.rs"]
mod trace;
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
pub(crate) proof fn cap_bound(i: int) requires 1 <= i <= 8 ensures cap(i) <= 4611686018427387904 {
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
pub open spec fn settings_result(s: Seq<u8>, ids: Seq<u64>, limit: Option<u64>) -> Result<Option<u64>,Error>
    decreases s.len(),
{
    if s.len() == 0 { Ok(limit) }
    else if ids.len() >= 64 { Err(Error::ExcessiveLoad) }
    else if !ready(s) || !ready(tail(s)) { Err(Error::Frame) }
    else {
        let id = value(s) as u64;
        if 2 <= id <= 5 || ids.contains(id) { Err(Error::Settings) }
        else { settings_result(tail(tail(s)), ids.push(id),
            if id == 6 { Some(value(tail(s)) as u64) } else { limit }) }
    }
}
pub open spec fn header(t: u64, n: int) -> Result<(),Error> {
    if t == 2 || t == 6 || t == 8 || t == 9 || t == 5 { Err(Error::Unexpected) }
    else if (t == 3 || t == 7 || t == 13) && !(1 <= n <= 8) { Err(Error::Frame) }
    else if n > 1048576 || (t == 1 && n > 65536) || (t == 4 && n > 1024) { Err(Error::ExcessiveLoad) }
    else { Ok(()) }
}
pub open spec fn fields(t: u64, b: Seq<u8>) -> Result<Option<u64>,Error> {
    if t == 4 { settings_result(b,Seq::empty(),None) }
    else if t == 3 || t == 7 || t == 13 {
        if ready(b) && span(b) == b.len() { Ok(Some(value(b) as u64)) } else { Err(Error::Frame) }
    } else { Ok(None) }
}
pub type Packet = Result<Option<(u64,Seq<u8>,Option<u64>,Seq<u8>)>,Error>;
pub open spec fn decoded(r: Result<Option<(h3::frame::Frame, &[u8])>,Error>) -> Packet {
    match r {
        Err(e) => Err(e), Ok(None) => Ok(None),
        Ok(Some((f,rest))) => Ok(Some((f.kind,f.payload@,f.parameter,rest@))),
    }
}
pub open spec fn packet(s: Seq<u8>) -> Packet {
    if !ready(s) || !ready(tail(s)) { Ok(None) }
    else {
        let t = value(s) as u64;
        let n = value(tail(s));
        let rest = tail(tail(s));
        if let Err(e) = header(t,n) { Err(e) }
        else if rest.len() < n { Ok(None) }
        else { match fields(t,rest.take(n)) {
            Err(e) => Err(e),
            Ok(p) => Ok(Some((t,rest.take(n),p,rest.skip(n)))),
        } }
    }
}
pub open spec fn legal(t: u64, b: Seq<u8>) -> bool {
    t <= h3::varint::MAX && header(t,b.len() as int).is_ok() && fields(t,b).is_ok()
}
pub open spec fn emitted(t: u64, b: Seq<u8>) -> Seq<u8> { wire(t) + wire(b.len() as u64) + b }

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

proof fn nonnegative(s: Seq<u8>)
    requires s.len() > 0, ensures fold(s) >= 0, decreases s.len(),
{
    if s.len() > 1 { nonnegative(s.drop_last()); }
}

proof fn integer_extension(s: Seq<u8>, more: Seq<u8>)
    requires ready(s),
    ensures ready(s+more), value(s+more) == value(s), tail(s+more) == tail(s)+more,
{
    assert((s+more).take(span(s)) =~= s.take(span(s)));
    assert(tail(s+more) =~= tail(s)+more);
}

// A decided read cannot be invalidated by later input. An undecided read
// consumes nothing: retry it on s + more, not on more alone.
proof fn packet_extension(s: Seq<u8>, more: Seq<u8>)
    ensures match packet(s) {
        Err(e) => packet(s+more) == Err(e),
        Ok(Some((t,b,p,left))) => packet(s+more) == Ok(Some((t,b,p,left+more))),
        Ok(None) => s.len() < 1048592,
    },
{
    if ready(s) && ready(tail(s)) {
        integer_extension(s,more);
        integer_extension(tail(s),more);
        let rest = tail(tail(s));
        let n = value(tail(s));
        nonnegative(tail(s).take(span(tail(s))));
        if 0 <= n <= rest.len() {
            assert((rest+more).take(n) =~= rest.take(n));
            assert((rest+more).skip(n) =~= rest.skip(n)+more);
        }
    }
}

fn frame_roundtrip(t: u64, body: &[u8], suffix: &[u8])
    requires legal(t,body@), body.len() + suffix.len() + 16 <= isize::MAX,
{
    let mut bytes = h3::frame::encode(t,body).unwrap();
    bytes.extend_from_slice(suffix);
    let n = body.len() as u64;
    proof {
        integer_roundtrip(n,body@ + suffix@);
        integer_roundtrip(t,wire(n) + (body@ + suffix@));
        assert(bytes@ =~= wire(t) + (wire(n) + (body@ + suffix@)));
        assert((body@ + suffix@).take(n as int) =~= body@);
        assert((body@ + suffix@).skip(n as int) =~= suffix@);
    }
    let (frame,rest) = h3::frame::decode(&bytes).unwrap().unwrap();
    assert(frame.kind == t && frame.payload@ == body@ && rest@ == suffix@);
}
}
