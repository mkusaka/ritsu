use vstd::prelude::*;
include!("support/ticket_steps.rs");

macro_rules! checked {
    (fn append(mut $b:ident: [u8;8], $v:ident: u8) -> [u8;8] $push:block
     fn remove($c:ident:[u8;8]) -> [u8;8] $pop:block
     fn seal(mut $d:ident:[u8;8]) -> [u8;8] $close:block) => {
        verus! {
            fn append(mut $b:[u8;8], $v:u8) -> (out:[u8;8])
                requires valid($b),
                ensures valid(out),
                    $b[7] < 7 ==> out[7] == $b[7] + 1 && contents(out) == contents($b).push($v),
                    $b[7] < 7 ==> out@ == $b@.update($b[7] as int,$v).update(7,($b[7]+1) as u8),
                    $b[7] >= 7 ==> out == $b,
            $push

            fn remove($c:[u8;8]) -> (out:[u8;8])
                requires valid($c),
                ensures valid(out), closed(out) == closed($c),
                    len($c) == 0 ==> out == $c,
                    len($c) > 0 ==> out == [$c[1],$c[2],$c[3],$c[4],$c[5],$c[6],0u8,($c[7]-1) as u8],
                    len($c) > 0 ==> out[7] + 1 == $c[7] && contents($c) == seq![$c[0]] + contents(out),
            $pop

            fn seal(mut $d:[u8;8]) -> (out:[u8;8])
                requires valid($d),
                ensures valid(out), closed(out), contents($d) == contents(out),
                    len(out) == len($d),
                    !closed($d) ==> out@==$d@.update(7,($d[7]+8) as u8),
                    closed($d) ==> out == $d,
            $close
        }
    }
}

verus! {
spec fn closed(b:[u8;8]) -> bool { b[7] >= 8 }
spec fn valid(b:[u8;8]) -> bool { b[7] < 16 }
spec fn len(b:[u8;8]) -> int { if closed(b) { b[7] - 8 } else { b[7] as int } }
spec fn contents(b:[u8;8]) -> Seq<u8> { b@.subrange(0,len(b)) }
}
ticket_steps!(checked);

verus! {
// The whole word represents the outstanding suffix. This is unbounded ghost
// history even when the byte values and physical queue state repeat.
struct History {
    accepted: Seq<u8>,
    delivered: Seq<u8>,
    sealed: bool,
}

spec fn represents(b:[u8;8], h:History) -> bool {
    &&& valid(b)
    &&& closed(b) == h.sealed
    &&& contents(b).len() <= 7
    &&& h.accepted == h.delivered + contents(b)
}

proof fn initial(b:[u8;8])
    requires b[7] == 0,
    ensures represents(b, History { accepted:seq![], delivered:seq![], sealed:false }),
{
    assert(contents(b) =~= Seq::<u8>::empty());
}

proof fn send_commit(b:[u8;8], t:[u8;8], h:History, v:u8)
    requires represents(b,h), b[7] < 7, valid(t),
        t[7] == b[7]+1, contents(t) == contents(b).push(v),
    ensures !h.sealed,
        represents(t,History {accepted:h.accepted.push(v),..h}),
{
    assert(h.accepted.push(v) =~= h.delivered + contents(t));
}

proof fn pop_commit(b:[u8;8], t:[u8;8], h:History)
    requires represents(b,h), len(b)>0, valid(t),
        t[7]+1 == b[7], closed(t) == closed(b),
        contents(b) == seq![b[0]] + contents(t),
    ensures represents(t,History{delivered:h.delivered.push(b[0]),..h}),
        h.delivered.len() < h.accepted.len(),
        h.accepted[h.delivered.len() as int] == b[0],
{
    assert(h.accepted =~= h.delivered.push(b[0]) + contents(t));
}

proof fn close_commit(b:[u8;8], t:[u8;8], h:History)
    requires represents(b,h), valid(t), closed(t), contents(t) == contents(b),
    ensures represents(t,History {sealed:true,..h}),
{}

// A current snapshot determines rejections without consuming any ticket.
proof fn rejected(b:[u8;8], h:History)
    requires represents(b,h),
    ensures
        (b[7] >= 8) <==> h.sealed,
        (b[7] == 7) <==> (!h.sealed && h.accepted.len() == h.delivered.len()+7),
        (b[7] == 0 || b[7] == 8) <==> h.accepted == h.delivered,
{
    if len(b) == 0 {
        assert(h.accepted =~= h.delivered);
    }
}
}
fn main() {}

use vstd::bytes::*;
verus! {
// Byte-level roundtrip for the whole-word CAS representation.
proof fn word_roundtrip(w:u64, b:[u8;8])
    ensures
        spec_u64_from_le_bytes(spec_u64_to_le_bytes(w)) == w,
        spec_u64_to_le_bytes(spec_u64_from_le_bytes(b@)) == b@,
{
    lemma_auto_spec_u64_to_from_le_bytes();
}
}
