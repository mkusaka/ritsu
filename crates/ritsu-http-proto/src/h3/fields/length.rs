use crate::framing;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
// lo..hi excludes outer OWS only. An interior space remains in the decimal.
pub(crate) open spec fn lengths(s: Seq<u8>, i: int, lo: int, hi: int, prev: Option<u64>) -> Option<u64>
    decreases s.len() - i,
{
    if i >= s.len() || s[i] == 44 {
        let n = framing::field_number(s.subrange(lo,hi));
        if n.is_none() || (prev.is_some() && prev != n) { None }
        else if i >= s.len() { n }
        else { lengths(s,i+1,i+1,i+1,n) }
    } else if s[i] == 32 || s[i] == 9 {
        if lo == hi { lengths(s,i+1,i+1,i+1,prev) }
        else { lengths(s,i+1,lo,hi,prev) }
    } else { lengths(s,i+1,lo,i+1,prev) }
}
}

// Reject even an empty last component. None on return means malformed, not absent.
#[allow(
    clippy::question_mark,
    reason = "Verus needs explicit returns for no_unwind"
)]
#[cfg_attr(verus_only, verus_spec(r => ensures r == lengths(s@,0,0,0,previous), no_unwind))]
pub(crate) fn length(s: &[u8], previous: Option<u64>) -> Option<u64> {
    let mut prev = previous;
    let mut lo = 0;
    let mut hi = 0;
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant lo <= hi <= i <= s.len(),
            lengths(s@,0,0,0,previous) == lengths(s@,i as int,lo as int,hi as int,prev),
        decreases s.len() - i,
    ))]
    loop {
        if i == s.len() || s[i] == b',' {
            let (_, tail) = s.split_at(lo);
            let (digits, _) = tail.split_at(hi - lo);
            #[cfg(verus_only)]
            proof! { assert(digits@ =~= s@.subrange(lo as int,hi as int)); }
            let Some(n) = framing::number(digits, 10) else {
                return None;
            };
            if !framing::consistent(prev, n) {
                return None;
            }
            if i == s.len() {
                return Some(n);
            }
            prev = Some(n);
            lo = i + 1;
            hi = lo;
        } else if s[i] == b' ' || s[i] == b'\t' {
            if lo == hi {
                lo = i + 1;
                hi = lo;
            }
        } else {
            hi = i + 1;
        }
        i += 1;
    }
}
