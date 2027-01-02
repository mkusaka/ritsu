//! Shared with proofs/hpack.rs. All sizes include the RFC 7541 §4.1 overhead.
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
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

// Each occurrence occupies an HTTP/1 prefix followed by name and value.
// Only the offsets move on dynamic insertion. Bytes stay in append order.
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Span {
    start: u16,
    mid: u16,
    end: u16,
    sensitive: bool,
}

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Arena {
    pub(crate) text: Vec<u8>,
    pub(super) spans: Vec<Span>,
}

#[cfg(verus_only)]
verus! {
    pub struct Item {
        pub name: Seq<u8>,
        pub value: Seq<u8>,
        pub sensitive: bool,
    }

    pub open spec fn charge_of(f: Item) -> nat { f.name.len() + f.value.len() + 32 }
    pub open spec fn bytes(s: Seq<Item>) -> nat
        decreases s.len(),
    {
        if s.len() == 0 { 0 } else { bytes(s.drop_last()) + charge_of(s.last()) }
    }

    impl View for Arena {
        type V = Seq<Item>;
        closed spec fn view(&self) -> Seq<Item> {
            Seq::new(self.spans.len() as nat, |i: int| {
                let p = self.spans@[i];
                Item { name: self.text@.subrange(p.start + 12, p.mid as int),
                    value: self.text@.subrange(p.mid as int, p.end as int), sensitive: p.sensitive }
            })
        }
    }
    impl Arena {
        pub closed spec fn storage_len(&self) -> nat { self.text@.len() }

        pub closed spec fn valid(&self) -> bool {
            forall|i: int| 0 <= i < self.spans.len() ==> {
                let p = #[trigger] self.spans@[i];
                p.start + 12 <= p.mid <= p.end <= self.text.len()
            }
        }
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl Arena {
    #[cfg_attr(verus_only, verus_spec(r => requires self.valid(),
        ensures r <= self.storage_len(), (i < self@.len()) == (r < self.storage_len()),
    ))]
    pub(crate) fn start(&self, i: usize) -> usize {
        if i < self.spans.len() {
            self.spans[i].start as usize
        } else {
            self.text.len()
        }
    }

    #[cfg_attr(verus_only, verus_spec(a => ensures a.valid(), a@ == Seq::<Item>::empty(), a.text.len() == 0))]
    pub(super) fn new() -> Self {
        Self {
            text: Vec::new(),
            spans: Vec::new(),
        }
    }

    #[cfg_attr(verus_only, verus_spec(ensures final(self).valid(), final(self)@ == Seq::<Item>::empty(), final(self).text.len() == 0))]
    pub(super) fn clear(&mut self) {
        self.text.clear();
        self.spans.clear();
    }

    #[cfg_attr(verus_only, verus_spec(n => ensures n == self@.len()))]
    pub(crate) fn len(&self) -> usize {
        self.spans.len()
    }

    #[cfg_attr(verus_only, verus_spec(r => requires self.valid(), i < self@.len(),
        ensures r.0@ == self@[i as int].name, r.1@ == self@[i as int].value, r.2 == self@[i as int].sensitive,
    ))]
    pub(crate) fn get(&self, i: usize) -> (&[u8], &[u8], bool) {
        let p = &self.spans[i];
        let mid = p.mid as usize;
        (
            &self.text[p.start as usize + 12..mid],
            &self.text[mid..p.end as usize],
            p.sensitive,
        )
    }

    #[cfg_attr(verus_only, verus_spec(
        requires old(self).valid(), old(self).text.len() + name.len() + value.len() + 32 <= 65536,
        ensures final(self).valid(), final(self).text.len() == old(self).text.len() + name.len() + value.len() + 12,
            final(self)@ == old(self)@.insert(if front { 0 } else { old(self)@.len() as int },
                Item { name: name@, value: value@, sensitive }),
    ))]
    fn store(&mut self, name: &[u8], value: &[u8], sensitive: bool, front: bool) {
        let start = self.text.len();
        let len = 12 + name.len() + value.len();
        #[expect(
            clippy::unwrap_used,
            reason = "Arena::store's verified limit fits the packed entry prefix"
        )]
        let prefix = super::packed::prefix(len, name.len(), value.len()).unwrap();
        self.text.reserve(len);
        self.text.extend_from_slice(&prefix);
        self.text.extend_from_slice(name);
        self.text.extend_from_slice(value);
        let span = Span {
            start: start as u16,
            mid: (start + 12 + name.len()) as u16,
            end: self.text.len() as u16,
            sensitive,
        };
        let at = if front { 0 } else { self.spans.len() };
        self.spans.insert(at, span);
        #[cfg(verus_only)]
        proof! {
            let expected = old(self)@.insert(at as int, Item { name: name@, value: value@, sensitive });
            assert forall|i: int| 0 <= i < self.spans.len() implies {
                let p = #[trigger] self.spans@[i];
                p.start + 12 <= p.mid <= p.end <= self.text.len() && self@[i] == expected[i]
            } by {
                let p = self.spans@[i];
                if i == at {
                    assert(self.text@.subrange(p.start + 12, p.mid as int) =~= name@);
                    assert(self.text@.subrange(p.mid as int, p.end as int) =~= value@);
                } else {
                    let j = if i < at { i } else { i - 1 };
                    assert(p == old(self).spans@[j]);
                    assert(self.text@.subrange(p.start + 12, p.mid as int) =~= old(self).text@.subrange(p.start + 12, p.mid as int));
                    assert(self.text@.subrange(p.mid as int, p.end as int) =~= old(self).text@.subrange(p.mid as int, p.end as int));
                }
            }
            assert(self@ =~= expected);
        }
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
    requires entries.valid(),
    ensures match r {
        None => index == 0 || index > 61 + entries@.len(),
        Some((name, value)) => if index <= 61 {
            index > 0 && (name, value) == fixed@[index - 1]
        } else {
            index < 62 + entries@.len() && name@ == entries@[index - 62].name &&
                value@ == entries@[index - 62].value
        },
    },
))]
pub(super) fn lookup<'a>(
    index: usize,
    entries: &'a Arena,
    fixed: &[(&'a [u8], &'a [u8]); 61],
) -> Option<(&'a [u8], &'a [u8])> {
    match slot(index, entries.len())? {
        Slot::Static(i) => Some(fixed[i]),
        Slot::Dynamic(i) => {
            let (name, value, _) = entries.get(i);
            Some((name, value))
        }
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures match r {
        Some(n) => n == used + name + value + 32 && n <= limit && name + value <= 8192 && count < 100,
        None => used + name + value + 32 > limit || name + value > 8192 || count >= 100,
    },
))]
pub(crate) fn charge(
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
    requires *old(used) == bytes(old(fields)@), *old(used) <= limit <= 65536, old(fields)@.len() <= 100,
        old(fields).valid(), old(fields).text.len() <= *old(used),
    ensures final(fields).valid(), final(fields).text.len() <= *final(used),
        *final(used) == bytes(final(fields)@), *final(used) <= limit, final(fields)@.len() <= 100,
        ok ==> final(fields)@.len() == old(fields)@.len() + 1 &&
            *final(used) == *old(used) + name.len() + value.len() + 32 && name.len() + value.len() <= 8192,
        ok ==> final(fields)@.drop_last() == old(fields)@ &&
            final(fields)@.last().name == name@ && final(fields)@.last().value == value@ &&
            final(fields)@.last().sensitive == sensitive,
        !ok ==> final(fields)@ == old(fields)@ && (old(fields)@.len() >= 100 ||
            name.len() + value.len() > 8192 || *old(used) + name.len() + value.len() + 32 > limit),
))]
pub(super) fn append(
    fields: &mut Arena,
    used: &mut usize,
    limit: usize,
    name: &[u8],
    value: &[u8],
    sensitive: bool,
) -> bool {
    let Some(total) = charge(*used, fields.len(), name.len(), value.len(), limit) else {
        return false;
    };
    fields.store(name, value, sensitive, false);
    *used = total;
    #[cfg(verus_only)]
    proof! {
        assert(fields@.drop_last() =~= old(fields)@);
        reveal_with_fuel(bytes, 2);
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

    pub open spec fn retained(before: Seq<Item>, after: Seq<Item>, room: usize) -> bool {
        &&& after.len() <= before.len()
        &&& after == before.take(after.len() as int)
        &&& bytes(after) <= room
        &&& after.len() < before.len() ==> bytes(before.take(after.len() as int + 1)) > room
    }
}

// A second update may grow the limit but cannot restore evicted entries.
#[cfg_attr(verus_only, verus_spec(r =>
    requires old(entries).valid(), *old(used) == bytes(old(entries)@), *old(used) <= *old(limit) <= 4096,
    ensures final(entries).valid(),
        *final(used) == bytes(final(entries)@), *final(used) <= *final(limit) <= 4096,
        leading(input@, *old(limit), 0) == match r {
            Some(rest) => Some((rest@, *final(limit))), None => None,
        },
        r.is_some() ==> r.unwrap().len() <= input.len(),
        r.is_some() && r.unwrap().len() == input.len() ==> final(entries)@ == old(entries)@,
        r.is_some() && r.unwrap().len() < input.len() ==>
            retained(old(entries)@, final(entries)@, parsed(input@, 31).unwrap().0),
))]
pub(super) fn updates<'a>(
    entries: &mut Arena,
    used: &mut usize,
    limit: &mut usize,
    input: &'a [u8],
) -> Option<&'a [u8]> {
    let mut rest = input;
    let mut count = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            0 <= count <= 2, rest.len() <= input.len(),
            entries.valid(), *used == bytes(entries@), *used <= *limit <= 4096,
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
    requires old(entries).valid(), *old(used) == bytes(old(entries)@),
    ensures final(entries).valid(),
        *final(used) == bytes(final(entries)@),
        retained(old(entries)@, final(entries)@, room),
        *old(used) <= room ==> final(entries)@ == old(entries)@,
))]
pub(super) fn evict(entries: &mut Arena, used: &mut usize, room: usize) {
    #[cfg_attr(verus_only, verus_spec(
        invariant
            entries.valid(), *used == bytes(entries@),
            *old(used) <= room ==> entries@ == old(entries)@ && *used == *old(used),
            entries@.len() <= old(entries)@.len(),
            entries@ == old(entries)@.take(entries@.len() as int),
            entries@.len() < old(entries)@.len() ==>
                bytes(old(entries)@.take(entries@.len() as int + 1)) > room,
        decreases entries@.len(),
    ))]
    while *used > room {
        #[cfg(verus_only)]
        proof! {
            reveal_with_fuel(bytes, 2);
            assert(entries@.drop_last() =~= old(entries)@.take(entries@.len() - 1));
        }
        #[cfg(verus_only)]
        proof_decl! { let ghost prior = *entries; }
        #[expect(
            clippy::unwrap_used,
            reason = "the eviction invariant equates positive used bytes with nonempty spans"
        )]
        let last = entries.spans.pop().unwrap();
        #[cfg(verus_only)]
        proof! {
            assert(last == prior.spans@[prior.spans.len() - 1]);
            assert(entries@ =~= prior@.drop_last());
            assert(charge_of(prior@.last()) == last.end - last.start + 20);
        }
        *used -= (last.end - last.start) as usize + 20;
    }
}

// Reclaim evicted bytes in batches. The alternate arena keeps its capacity.
#[cfg_attr(verus_only, verus_spec(
    requires old(entries).valid(), bytes(old(entries)@) <= 4096,
    ensures final(entries).valid(), final(entries)@ == old(entries)@,
        final(entries).text.len() <= bytes(final(entries)@),
))]
fn repack(entries: &mut Arena, spare: &mut Arena) {
    spare.clear();
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant *entries == *old(entries), entries.valid(), bytes(entries@) <= 4096,
            i <= entries@.len(), spare.valid(), spare@ == entries@.take(i as int),
            spare.text.len() <= bytes(spare@),
        decreases entries@.len() - i,
    ))]
    while i < entries.len() {
        let (name, value, sensitive) = entries.get(i);
        #[cfg(verus_only)]
        proof! { super::next_bytes(entries@, i as int); }
        spare.store(name, value, sensitive, false);
        #[cfg(verus_only)]
        proof! { assert(spare@ =~= entries@.take(i + 1)); }
        i += 1;
    }
    #[cfg(verus_only)]
    proof! { assert(spare@ =~= entries@); }
    core::mem::swap(entries, spare);
}

#[cfg_attr(verus_only, verus_spec(
    requires old(entries).valid(), *old(used) == bytes(old(entries)@), limit <= 4096,
        field.0.len() + field.1.len() <= 8192,
    ensures final(entries).valid(), *final(used) == bytes(final(entries)@),
        *final(used) <= limit,
        field.0.len() + field.1.len() + 32 > limit ==> final(entries)@.len() == 0,
        field.0.len() + field.1.len() + 32 <= limit ==> final(entries)@.len() > 0 && final(entries)@[0].name == field.0@ &&
            final(entries)@[0].value == field.1@ && final(entries)@[0].sensitive == field.2 &&
            retained(old(entries)@, final(entries)@.drop_first(), (limit - field.0.len() - field.1.len() - 32) as usize),
))]
pub(super) fn insert(
    entries: &mut Arena,
    spare: &mut Arena,
    used: &mut usize,
    limit: usize,
    field: (&[u8], &[u8], bool),
) {
    let bytes = field.0.len() + field.1.len() + 32;
    if bytes > limit {
        evict(entries, used, 0);
        #[cfg(verus_only)]
        proof! { reveal_with_fuel(self::bytes, 2); }
        return;
    }
    evict(entries, used, limit - bytes);
    if entries.text.len() > 8192 - bytes {
        repack(entries, spare);
    }
    #[cfg(verus_only)]
    proof! { super::prepend(entries@, Item { name: field.0@, value: field.1@, sensitive: field.2 }); }
    entries.store(field.0, field.1, field.2, true);
    *used += bytes;
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures match r {
        Some(v) => v == n + digit * place,
        None => n + digit * place > usize::MAX,
    },
))]
pub(crate) fn accumulate(n: usize, digit: u64, place: u64) -> Option<usize> {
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
            super::weight_fits(i as nat + 1);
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
