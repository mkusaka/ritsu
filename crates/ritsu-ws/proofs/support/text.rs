use crate::std_specs::repairable;
use vstd::prelude::*;
use vstd::utf8::*;

verus! {
// Keep the recursive scalar decoder out of the frame loop's solver context.
pub closed spec fn complete(b: Seq<u8>) -> bool { valid_utf8(b) }
pub closed spec fn possible(b: Seq<u8>) -> bool { repairable(b) }

pub proof fn classify(b: Seq<u8>)
    ensures complete(b) == valid_utf8(b), possible(b) == repairable(b), complete(b) ==> possible(b),
{
    assert(b + Seq::empty() =~= b);
    if valid_utf8(b) { assert(valid_utf8(b + Seq::empty())); }
}

// A complete prefix can neither repair nor invalidate the remaining bytes.
pub proof fn cancel(a: Seq<u8>, b: Seq<u8>)
    requires valid_utf8(a),
    ensures valid_utf8(a + b) == valid_utf8(b),
{
    if valid_utf8(b) {
        valid_utf8_concat(a, b);
    } else {
        assert((a + b).take(a.len() as int) =~= a);
        assert((a + b).skip(a.len() as int) =~= b);
        partial_valid_partial_invalid_utf8(a + b, a.len() as int);
    }
}

pub proof fn prefix(a: Seq<u8>, b: Seq<u8>, rest: Seq<u8>)
    requires valid_utf8(a), !repairable(b),
    ensures !repairable(a + b + rest),
{
    if repairable(a + b + rest) {
        let t = choose|t: Seq<u8>| #[trigger] valid_utf8(a + b + rest + t);
        assert(a + b + rest + t =~= a + (b + (rest + t)));
        cancel(a, b + (rest + t));
        assert(valid_utf8(b + (rest + t)));
    }
}

pub open spec fn tail(b: Seq<u8>) -> bool {
    &&& b.len() <= 3
    &&& repairable(b)
    &&& forall|i: int| 0 < i <= b.len() ==> !valid_utf8(#[trigger] b.take(i))
}

pub proof fn empty()
    ensures tail(Seq::<u8>::empty()),
{
    let e = Seq::<u8>::empty();
    assert(e + e =~= e);
    assert(valid_utf8(e + e));
}

pub proof fn suffix(b: Seq<u8>, n: int)
    requires 0 <= n <= b.len(), valid_utf8(b.take(n)), b.len() - n <= 3,
        repairable(b), forall|i: int| n < i <= b.len() ==> !valid_utf8(#[trigger] b.take(i)),
    ensures tail(b.skip(n)),
{
    let s = b.skip(n);
    let t = choose|t: Seq<u8>| #[trigger] valid_utf8(b + t);
    assert(b + t =~= b.take(n) + (s + t));
    cancel(b.take(n), s + t);
    assert(valid_utf8(s + t));
    assert forall|i: int| 0 < i <= s.len() implies !valid_utf8(#[trigger] s.take(i)) by {
        assert(b.take(n + i) =~= b.take(n) + s.take(i));
        cancel(b.take(n), s.take(i));
    }
}

pub proof fn joined(text: Seq<char>, t: Seq<u8>)
    requires tail(t),
    ensures repairable(encode_utf8(text) + t), valid_utf8(encode_utf8(text) + t) == (t.len() == 0),
{
    let a = encode_utf8(text);
    encode_utf8_valid_utf8(text);
    cancel(a, t);
    assert(t.take(t.len() as int) =~= t);
    let u = choose|u: Seq<u8>| #[trigger] valid_utf8(t + u);
    valid_utf8_concat(a, t + u);
    assert(a + t + u =~= a + (t + u));
    assert(valid_utf8(a + t + u));
}
}
