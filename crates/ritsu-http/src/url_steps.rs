//! Target validation and path segment stack used by URL normalization.
#[cfg(verus_only)]
use vstd::prelude::*;

/// After valid_host, a final bracket ends the host, not a port.
#[cfg_attr(verus_only, verus_spec(end => ensures
    end <= raw.len(),
    end < raw.len() ==> raw[end as int] == 58 && raw@.last() != 93,
    raw.len() > 0 && raw@.last() != 93 ==> forall|j:int| end < j < raw.len() ==> raw[j] != 58,
    end == raw.len() && raw.len() > 0 && raw@.last() != 93 ==> !raw@.contains(58u8),
))]
pub(super) fn host_end(raw: &[u8]) -> usize {
    let mut i = raw.len();
    if i > 0 && raw[i - 1] == b']' {
        return i;
    }
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= raw.len(), raw.len() > 0 ==> raw@.last() != 93,
            forall|j:int| i <= j < raw.len() ==> raw[j] != 58,
        decreases i,
    ))]
    while i > 0 {
        i -= 1;
        if raw[i] == b':' {
            return i;
        }
    }
    raw.len()
}

#[cfg(verus_only)]
verus! {
pub open spec fn decimal(d: Seq<u8>) -> int
    decreases d.len(),
{
    if d.len() == 0 { 0 } else { decimal(d.drop_last()) * 10 + d.last() - 48 }
}
proof fn overflow(d: Seq<u8>, k: int)
    requires 0 <= k <= d.len(), decimal(d.take(k)) > 65535,
        forall|j:int| 0 <= j < d.len() ==> 48 <= #[trigger] d[j] <= 57,
    ensures decimal(d) > 65535,
    decreases d.len(),
{
    if k == d.len() {
        assert(d.take(k) =~= d);
    } else {
        assert(d.drop_last().take(k) =~= d.take(k));
        overflow(d.drop_last(), k);
        assert(d[d.len() - 1] >= 48);
    }
}
}

// valid_host has already checked that every byte is a digit.
#[cfg_attr(verus_only, verus_spec(out =>
    requires forall|j:int| 0 <= j < digits.len() ==> 48 <= #[trigger] digits[j] <= 57,
    ensures match out {
        Some(port) => port == decimal(digits@) && port != 0,
        None => decimal(digits@) == 0 || decimal(digits@) > 65535,
    },
))]
pub(super) fn explicit_port(digits: &[u8]) -> Option<u16> {
    let mut n = 0u32;
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= digits.len(), n <= 65535,
            n == decimal(digits@.take(i as int)),
            forall|j:int| 0 <= j < digits.len() ==> 48 <= #[trigger] digits[j] <= 57,
        decreases digits.len() - i,
    ))]
    while i < digits.len() {
        n = n * 10 + (digits[i] - b'0') as u32;
        #[cfg(verus_only)]
        proof! {
            let next = digits@.take(i + 1);
            assert(next.drop_last() =~= digits@.take(i as int));
            assert(next.last() == digits@[i as int]);
            assert(n == decimal(next));
        }
        i += 1;
        if n > 65535 {
            #[cfg(verus_only)]
            proof! { overflow(digits@, i as int); }
            return None;
        }
    }
    #[cfg(verus_only)]
    proof! { assert(digits@.take(i as int) =~= digits@); }
    if n == 0 {
        None
    } else {
        Some(n as u16)
    }
}

#[cfg_attr(verus_only, verus_spec(ok => ensures
    ok == (forall|i: int| 0 <= i < bytes.len() ==> 33 <= #[trigger] bytes[i] <= 126),
    ok ==> forall|i: int| 0 <= i < bytes.len() ==> {
        let b = #[trigger] bytes[i];
        b != 0 && b != 10 && b != 13 && b != 32
    },
))]
pub(super) fn graphic(bytes: &[u8]) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= bytes.len(),
            forall|j: int| 0 <= j < i ==> 33 <= #[trigger] bytes[j] <= 126,
        decreases bytes.len() - i,
    ))]
    while i < bytes.len() {
        if !bytes[i].is_ascii_graphic() {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg_attr(verus_only, verus_spec(ensures
    final(kept)@ == if dots == 0 { old(kept)@.push(segment) } else {
        let prefix = if dots == 2 && old(kept)@.len() > 0 {
            old(kept)@.drop_last()
        } else { old(kept)@ };
        if last { prefix.push("") } else { prefix }
    },
))]
pub(super) fn push_segment<'a>(kept: &mut Vec<&'a str>, segment: &'a str, dots: usize, last: bool) {
    match dots {
        0 => kept.push(segment),
        count => {
            if count == 2 {
                kept.pop();
            }
            if last {
                kept.push("");
            }
        }
    }
}
