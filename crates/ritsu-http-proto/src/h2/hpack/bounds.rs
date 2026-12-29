//! Shared with proofs/hpack.rs. All sizes include the RFC 7541 §4.1 overhead.
#[cfg(verus_only)]
use vstd::prelude::*;

/// A field before HTTP validation. Octets need not be UTF-8.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, PartialEq, Eq)]
pub struct Field {
    /// Unvalidated name, including the colon for pseudo-fields.
    pub name: Vec<u8>,
    /// Unvalidated value.
    pub value: Vec<u8>,
    /// Preserve a never-indexed representation when forwarding this field.
    pub sensitive: bool,
}

#[cfg(verus_only)]
verus! {
    pub open spec fn cost(f: Field) -> nat {
        f.name@.len() + f.value@.len() + 32
    }

    pub open spec fn size(s: Seq<Field>) -> nat
        decreases s.len(),
    {
        if s.len() == 0 { 0 } else { size(s.drop_last()) + cost(s.last()) }
    }
}

// Index 62 is the newest dynamic entry. Return offsets in the respective
// tables, never the one-based wire index.
#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Slot {
    Static(usize),
    Dynamic(usize),
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures match r {
        Some(Slot::Static(i)) => i < 61 && index == i + 1,
        Some(Slot::Dynamic(i)) => i < count && index == i + 62,
        None => index == 0 || index > 61 + count,
    },
))]
pub(super) fn slot(index: usize, count: usize) -> Option<Slot> {
    if index == 0 {
        None
    } else if index <= 61 {
        Some(Slot::Static(index - 1))
    } else if index - 62 < count {
        Some(Slot::Dynamic(index - 62))
    } else {
        None
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures match r {
        None => index == 0 || index > 61 + entries.len(),
        Some((name, value)) => if index <= 61 {
            index > 0 && (name, value) == fixed@[index - 1]
        } else {
            index < 62 + entries.len() && name@ == entries@[index - 62].name@ &&
                value@ == entries@[index - 62].value@
        },
    },
))]
pub(super) fn lookup<'a>(
    index: usize,
    entries: &'a [Field],
    fixed: &[(&'a [u8], &'a [u8]); 61],
) -> Option<(&'a [u8], &'a [u8])> {
    match slot(index, entries.len())? {
        Slot::Static(i) => Some(fixed[i]),
        Slot::Dynamic(i) => {
            let field = &entries[i];
            Some((&field.name, &field.value))
        }
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures match r {
        Some(n) => n == used + name + value + 32 && n <= limit && name + value <= 8192 && count < 100,
        None => used + name + value + 32 > limit || name + value > 8192 || count >= 100,
    },
))]
pub(super) fn charge(
    used: usize,
    count: usize,
    name: usize,
    value: usize,
    limit: usize,
) -> Option<usize> {
    if count >= 100 || name > 8192 || value > 8192 - name {
        return None;
    }
    let bytes = name + value + 32;
    if bytes > limit || used > limit - bytes {
        None
    } else {
        Some(used + bytes)
    }
}

// Do not copy even an indexed field until this occurrence has been charged.
#[cfg_attr(verus_only, verus_spec(ok =>
    requires *old(used) == size(old(fields)@), *old(used) <= limit, old(fields)@.len() <= 100,
    ensures
        *final(used) == size(final(fields)@), *final(used) <= limit, final(fields)@.len() <= 100,
        ok ==> final(fields)@.len() == old(fields)@.len() + 1 &&
            *final(used) == *old(used) + name.len() + value.len() + 32 && name.len() + value.len() <= 8192,
        ok ==> final(fields)@.drop_last() == old(fields)@ &&
            final(fields)@.last().name@ == name@ && final(fields)@.last().value@ == value@ &&
            final(fields)@.last().sensitive == sensitive,
        !ok ==> final(fields)@ == old(fields)@,
))]
pub(super) fn append(
    fields: &mut Vec<Field>,
    used: &mut usize,
    limit: usize,
    name: &[u8],
    value: &[u8],
    sensitive: bool,
) -> bool {
    let Some(total) = charge(*used, fields.len(), name.len(), value.len(), limit) else {
        return false;
    };
    let mut field = Field {
        name: Vec::new(),
        value: Vec::new(),
        sensitive,
    };
    field.name.extend_from_slice(name);
    field.value.extend_from_slice(value);
    fields.push(field);
    *used = total;
    #[cfg(verus_only)]
    proof! {
        assert(fields@.drop_last() =~= old(fields)@);
        reveal_with_fuel(size, 2);
    }
    true
}

#[cfg(verus_only)]
verus! {
    pub open spec fn leading(s: Seq<u8>, cap: usize, count: nat) -> Option<(Seq<u8>, usize)>
        decreases 2 - count,
    {
        if s.len() == 0 || (s[0] & 224u8) != 32 {
            Some((s, cap))
        } else if count >= 2 || parsed(s, 31).is_none() {
            None
        } else {
            let (n, len) = parsed(s, 31).unwrap();
            if n > 4096 || (count == 1 && n < cap) {
                None
            } else {
                leading(s.skip(len as int), n, count + 1)
            }
        }
    }

    pub open spec fn retained(before: Seq<Field>, after: Seq<Field>, room: usize) -> bool {
        &&& after.len() <= before.len()
        &&& after == before.take(after.len() as int)
        &&& size(after) <= room
        &&& after.len() < before.len() ==> size(before.take(after.len() as int + 1)) > room
    }
}

// A second update may grow the limit but cannot restore evicted entries.
#[cfg_attr(verus_only, verus_spec(r =>
    requires *old(used) == size(old(entries)@), *old(used) <= *old(limit) <= 4096,
    ensures
        *final(used) == size(final(entries)@), *final(used) <= *final(limit) <= 4096,
        leading(input@, *old(limit), 0) == match r {
            Some(rest) => Some((rest@, *final(limit))), None => None,
        },
        r.is_some() ==> r.unwrap().len() <= input.len(),
        r.is_some() && r.unwrap().len() == input.len() ==> final(entries)@ == old(entries)@,
        r.is_some() && r.unwrap().len() < input.len() ==>
            retained(old(entries)@, final(entries)@, parsed(input@, 31).unwrap().0),
))]
pub(super) fn updates<'a>(
    entries: &mut Vec<Field>,
    used: &mut usize,
    limit: &mut usize,
    input: &'a [u8],
) -> Option<&'a [u8]> {
    let mut rest = input;
    let mut count = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            0 <= count <= 2, rest.len() <= input.len(),
            *used == size(entries@), *used <= *limit <= 4096,
            leading(input@, *old(limit), 0) == leading(rest@, *limit, count as nat),
            count == 0 ==> rest@ == input@ && entries@ == old(entries)@,
            count > 0 ==> rest.len() < input.len() && parsed(input@, 31).is_some() &&
                retained(old(entries)@, entries@, parsed(input@, 31).unwrap().0),
            count == 1 ==> *limit == parsed(input@, 31).unwrap().0,
        decreases 2 - count,
    ))]
    while !rest.is_empty() && rest[0] & 0xe0 == 0x20 {
        let (n, len) = integer(rest, 31)?;
        if n > 4096 || count == 2 || (count == 1 && n < *limit) {
            return None;
        }
        rest = &rest[len..];
        evict(entries, used, n);
        *limit = n;
        count += 1;
    }
    Some(rest)
}

// Pop only the oldest entries. The last pop, if any, was necessary.
#[cfg_attr(verus_only, verus_spec(
    requires *old(used) == size(old(entries)@),
    ensures
        *final(used) == size(final(entries)@),
        retained(old(entries)@, final(entries)@, room),
        *old(used) <= room ==> final(entries)@ == old(entries)@,
))]
pub(super) fn evict(entries: &mut Vec<Field>, used: &mut usize, room: usize) {
    #[cfg_attr(verus_only, verus_spec(
        invariant
            *used == size(entries@),
            *old(used) <= room ==> entries@ == old(entries)@ && *used == *old(used),
            entries@.len() <= old(entries)@.len(),
            entries@ == old(entries)@.take(entries@.len() as int),
            entries@.len() < old(entries)@.len() ==>
                size(old(entries)@.take(entries@.len() as int + 1)) > room,
        decreases entries@.len(),
    ))]
    while *used > room {
        #[cfg(verus_only)]
        proof! {
            reveal_with_fuel(size, 2);
            assert(entries@.drop_last() =~= old(entries)@.take(entries@.len() - 1));
        }
        let last = entries.pop().unwrap();
        *used -= last.name.len() + last.value.len() + 32;
    }
}

#[cfg_attr(verus_only, verus_spec(
    requires *old(used) == size(old(entries)@), cost(*field) <= 8224,
    ensures
        *final(used) == size(final(entries)@),
        *final(used) <= limit,
        cost(*field) > limit ==> final(entries)@.len() == 0,
        cost(*field) <= limit ==> final(entries)@.len() > 0 && final(entries)@[0].name@ == field.name@ &&
            final(entries)@[0].value@ == field.value@ && final(entries)@[0].sensitive == field.sensitive &&
            final(entries)@.drop_first() == old(entries)@.take(final(entries)@.len() - 1),
        cost(*field) <= limit && final(entries)@.len() <= old(entries)@.len() ==>
            size(old(entries)@.take(final(entries)@.len() as int)) + cost(*field) > limit,
))]
pub(super) fn insert(entries: &mut Vec<Field>, used: &mut usize, limit: usize, field: &Field) {
    let bytes = field.name.len() + field.value.len() + 32;
    if bytes > limit {
        evict(entries, used, 0);
        #[cfg(verus_only)]
        proof! { reveal_with_fuel(size, 2); }
        return;
    }
    evict(entries, used, limit - bytes);
    let copy = Field {
        name: field.name.clone(),
        value: field.value.clone(),
        sensitive: field.sensitive,
    };
    #[cfg(verus_only)]
    proof! { super::prepend(entries@, copy); }
    entries.insert(0, copy);
    *used += bytes;
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures match r {
        Some(v) => v == n + digit * place,
        None => n + digit * place > usize::MAX,
    },
))]
fn accumulate(n: usize, digit: u64, place: u64) -> Option<usize> {
    let part = digit.checked_mul(place)?;
    if part > usize::MAX as u64 {
        return None;
    }
    n.checked_add(part as usize)
}

#[cfg(verus_only)]
verus! {
    // Mathematical place value of the digit at wire offset i (prefix at zero).
    pub open spec fn weight(i: nat) -> nat
        decreases i,
    {
        if i <= 1 { 1 } else { 128 * weight((i - 1) as nat) }
    }

    pub open spec fn digits(s: Seq<u8>, i: nat, n: nat) -> Option<(usize, usize)>
        decreases 10 - i,
    {
        if i >= 10 || i >= s.len() {
            None
        } else {
            let b = s[i as int];
            let sum = n + (b & 127u8) as nat * weight(i);
            if sum > usize::MAX {
                None
            } else if b < 128 {
                Some((sum as usize, (i + 1) as usize))
            } else {
                digits(s, i + 1, sum)
            }
        }
    }

    pub open spec fn parsed(s: Seq<u8>, mask: u8) -> Option<(usize, usize)> {
        if s.len() == 0 {
            None
        } else if s[0] & mask == mask {
            digits(s, 1, mask as nat)
        } else {
            Some(((s[0] & mask) as usize, 1usize))
        }
    }

    proof fn weight_fits(i: nat)
        requires 1 <= i <= 10,
        ensures weight(i) <= u64::MAX,
    {
        assert(weight(10) == 9223372036854775808nat) by (compute);
        assert(weight(i) <= weight(10)) by {
            reveal_with_fuel(weight, 11);
        }
    }
}

// At most nine base-128 digits after the prefix. Reject arithmetic that
// would not fit the host even when the caller subsequently checks a limit.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == parsed(input@, mask),
        r.is_some() ==> 1 <= r.unwrap().1 <= 10 && r.unwrap().1 <= input.len(),
))]
pub(super) fn integer(input: &[u8], mask: u8) -> Option<(usize, usize)> {
    if input.is_empty() {
        return None;
    }
    let mut n = (input[0] & mask) as usize;
    let mut i = 1;
    if n != mask as usize {
        return Some((n, i));
    }
    let mut place = 1u64;
    #[cfg_attr(verus_only, verus_spec(
        invariant 1 <= i <= 10, i <= input.len(),
            place == weight(i as nat),
            parsed(input@, mask) == digits(input@, i as nat, n as nat),
        decreases 10 - i,
    ))]
    while i < 10 && i < input.len() {
        #[cfg(verus_only)]
        proof! {
            weight_fits(i as nat + 1);
            assert(weight(i as nat + 1) == 128 * place);
        }
        let byte = input[i];
        let digit = (byte & 127) as u64;
        n = accumulate(n, digit, place)?;
        i += 1;
        if byte < 128 {
            return Some((n, i));
        }
        place = place.checked_mul(128)?;
    }
    None
}
