use super::{bounds::charge, decode::Fixed, Block, Error, Field};
#[cfg(verus_only)]
use super::{
    bounds::{cost, size},
    decode::{bounded, budget},
};
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
    #[verifier::opaque]
    pub(super) open spec fn protected(name: Seq<u8>) -> bool {
        use super::packed::same;
        same(name, b"authorization"@) || same(name, b"proxy-authorization"@) ||
            same(name, b"cookie"@) || same(name, b"set-cookie"@)
    }

    pub(super) open spec fn promoted(f: Field) -> bool {
        f.sensitive || protected(f.name@)
    }

    pub(super) open spec fn header(tag: u8, mask: u8, n: usize) -> Seq<u8> {
        let r = (n - mask) as usize;
        if n < mask { seq![tag | n as u8] }
        else if r < 128 { seq![tag | mask, r as u8] }
        else { seq![tag | mask, 128u8 | r as u8, (r >> 7) as u8] }
    }

    pub(super) open spec fn literal(data: Seq<u8>) -> Seq<u8> {
        header(0, 127, data.len() as usize) + data
    }

    pub(super) open spec fn reference(t: Fixed, f: Field, never: bool, b: Seq<u8>, i: usize) -> bool {
        let tag = if never { 16u8 } else { 0u8 };
        &&& 1 <= i <= 61
        &&& t@[i - 1].0@ == f.name@
        &&& b == header(tag, 15, i) + literal(f.value@) ||
            (!never && t@[i - 1].1@ == f.value@ && b == seq![128u8 | i as u8])
    }

    pub(super) open spec fn representation(t: Fixed, f: Field, never: bool, b: Seq<u8>) -> bool {
        let tag = if never { 16u8 } else { 0u8 };
        &&& f.sensitive ==> never
        &&& b.len() > 0
        &&& never ==> (b[0] & 240u8) == 16
        &&& (b == header(tag, 15, 0) + literal(f.name@) + literal(f.value@) ||
            exists|i: usize| #[trigger] reference(t, f, never, b, i))
    }

    pub(super) open spec fn sent(t: Fixed, fs: Seq<Field>, bytes: Seq<u8>) -> bool
        decreases fs.len(),
    {
        if fs.len() == 0 { bytes.len() == 0 }
        else {
            exists|prior: Seq<u8>, b: Seq<u8>|
                bytes == #[trigger] (prior + b) && sent(t, fs.drop_last(), prior) &&
                representation(t, fs.last(), promoted(fs.last()), b)
        }
    }
}

#[cfg_attr(verus_only, verus_spec(r => ensures r == protected(name@)))]
fn protect(name: &[u8]) -> bool {
    use super::packed::matches_name;
    #[cfg(verus_only)]
    proof! { reveal(protected); }
    matches_name(name, b"authorization")
        || matches_name(name, b"proxy-authorization")
        || matches_name(name, b"cookie")
        || matches_name(name, b"set-cookie")
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures r.is_ok() == bounded(fields@, block),
        r.is_ok() ==> r.unwrap().len() <= size(fields@) && sent(*fixed, fields@, r.unwrap()@),
))]
pub(super) fn encode(block: Block, fields: &[Field], fixed: &Fixed) -> Result<Vec<u8>, Error> {
    // Preflight the entire list. At most seven extra wire bytes per field,
    // less than the 32 charged for each occurrence.
    let mut used = 0;
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        i <= fields.len(), used == size(fields@.take(i as int)), used <= budget(block), i <= 100,
        forall|j: int| 0 <= j < i ==> cost(#[trigger] fields@[j]) <= 8224,
        decreases fields.len() - i,
    ))]
    while i < fields.len() {
        let field = &fields[i];
        #[cfg(verus_only)]
        proof! { super::round_trip::next_cost(fields@, i as int); }
        used = charge(used, i, field.name.len(), field.value.len(), block.limit())
            .ok_or(Error::Limit)?;
        i += 1;
    }
    #[cfg(verus_only)]
    proof! { assert(fields@.take(fields.len() as int) =~= fields@); }
    let mut out = Vec::new();
    i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        i <= fields.len() <= 100, used == size(fields@), used <= budget(block),
        out.len() <= size(fields@.take(i as int)),
        sent(*fixed, fields@.take(i as int), out@),
        forall|j: int| 0 <= j < fields.len() ==> cost(#[trigger] fields@[j]) <= 8224,
        decreases fields.len() - i,
    ))]
    while i < fields.len() {
        let field = &fields[i];
        let never = field.sensitive || protect(&field.name);
        #[cfg(verus_only)]
        proof_decl! { let ghost prior = out@; }
        emit(&mut out, field, fixed, never);
        #[cfg(verus_only)]
        proof! {
            assert(fields@.take(i + 1).drop_last() =~= fields@.take(i as int));
            assert(fields@.take(i + 1).last() == *field);
            reveal_with_fuel(size, 2);
            super::sent_step(*fixed, fields@.take(i + 1), prior, out@, never);
        }
        i += 1;
    }
    Ok(out)
}

#[cfg_attr(verus_only, verus_spec(
    requires cost(*field) <= 8224, field.sensitive ==> never,
    ensures old(out).len() < final(out).len() <= old(out).len() + cost(*field),
        final(out)@.take(old(out).len() as int) == old(out)@,
        representation(*fixed, *field, never, final(out)@.skip(old(out).len() as int)),
))]
fn emit(out: &mut Vec<u8>, field: &Field, fixed: &Fixed, never: bool) {
    let mut index = 0;
    // The native response adapter supplies these two ordinary names by default.
    let mut i = if field.name.as_slice() == b"content-length" {
        27
    } else if field.name.as_slice() == b"date" {
        32
    } else {
        0
    };
    #[cfg_attr(verus_only, verus_spec(invariant
        i <= 61, index <= 61, out@ == old(out)@, field.sensitive ==> never,
        index > 0 ==> fixed@[index - 1].0@ == field.name@,
        decreases fixed.len() - i,
    ))]
    while i < fixed.len() {
        let (name, value) = fixed[i];
        if name == field.name.as_slice() {
            #[cfg(verus_only)]
            proof! { assert(name@ =~= field.name@); }
            if index == 0 {
                index = i + 1;
            }
            if !never && value == field.value.as_slice() {
                out.push(0x80 | (i + 1) as u8);
                #[cfg(verus_only)]
                proof! {
                    assert(value@ =~= field.value@);
                    assert(out@.skip(old(out).len() as int) =~= seq![128u8 | (i + 1) as u8]);
                    assert(out@.take(old(out).len() as int) =~= old(out)@);
                    assert(reference(*fixed, *field, never, out@.skip(old(out).len() as int), (i + 1) as usize));
                }
                return;
            }
            // Appendix A repeats names only for pseudo-fields.
            if field.name.first() != Some(&b':') {
                break;
            }
        }
        i += 1;
    }
    prefix(out, if never { 0x10 } else { 0 }, 15, index);
    if index == 0 {
        raw(out, &field.name);
    }
    raw(out, &field.value);
    #[cfg(verus_only)]
    proof! {
        let b = out@.skip(old(out).len() as int);
        let tag = if never { 16u8 } else { 0u8 };
        assert(out@.take(old(out).len() as int) =~= old(out)@);
        if index == 0 {
            assert(b =~= header(tag, 15, 0) + literal(field.name@) + literal(field.value@));
        } else {
            assert(b =~= header(tag, 15, index) + literal(field.value@));
            assert(reference(*fixed, *field, never, b, index));
        }
        if never {
            assert(index < 15usize ==> ((16u8 | index as u8) & 240u8) == 16u8) by (bit_vector);
            assert(b[0] == header(16, 15, index)[0]);
            assert((31u8 & 240u8) == 16u8) by (bit_vector);
            assert((16u8 | 15u8) == 31u8) by (bit_vector);
            assert((b[0] & 240u8) == 16);
        }
    }
}

#[cfg_attr(verus_only, verus_spec(
    requires data.len() <= 8192,
    ensures final(out)@ == old(out)@ + literal(data@),
))]
fn raw(out: &mut Vec<u8>, data: &[u8]) {
    prefix(out, 0, 127, data.len());
    out.extend_from_slice(data);
    #[cfg(verus_only)]
    proof! { assert(out@ =~= old(out)@ + literal(data@)); }
}

#[cfg_attr(verus_only, verus_spec(
    requires n <= 8192,
    ensures final(out)@ == old(out)@ + header(tag, mask, n),
))]
pub(super) fn prefix(out: &mut Vec<u8>, tag: u8, mask: u8, n: usize) {
    if n < mask as usize {
        out.push(tag | n as u8);
        #[cfg(verus_only)]
        proof! { assert(out@ =~= old(out)@ + header(tag, mask, n)); }
        return;
    }
    out.push(tag | mask);
    let mut rest = n - mask as usize;
    #[cfg_attr(verus_only, verus_spec(invariant
        rest <= 8192, out@.push(rest as u8) == old(out)@ + header(tag, mask, n) ||
            (rest >= 128 && rest == n - mask && out@ == old(out)@.push(tag | mask)),
        rest >= 128 ==> rest == n - mask && out@ == old(out)@.push(tag | mask),
        decreases rest,
    ))]
    while rest >= 128 {
        #[cfg(verus_only)]
        proof! { assert(rest <= 8192usize ==> (rest >> 7) < 128usize) by (bit_vector); }
        out.push(128 | rest as u8);
        rest >>= 7;
    }
    out.push(rest as u8);
}
