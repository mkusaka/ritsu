use super::bounds::{charge, Field};
use super::line::{line, Entry};
use super::stream::section;
use super::Error;
#[cfg(verus_only)]
use super::{bounds::size, line::*, spec::*};
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(r =>
    requires t.len() == 99, limit <= 65536,
        forall|d: &[u8], buf: &mut [u8]| buf.len() <= 8192 ==> #[trigger] expand.requires((d, buf)),
    ensures
        r.is_ok() ==> input.len() <= 65536 && input.len() >= 2 && input[0] == 0 && input[1] < 128
            && traced(t@,input@,r.unwrap()@,input.len() as int)
            && r.unwrap().len() <= 100 && size(r.unwrap()@) <= limit
            && forall|i:int| 0 <= i < r.unwrap().len() ==> len(item(#[trigger] r.unwrap()@[i])) <= 8192,
        forall|fs: Seq<Field>| #[trigger] certificate(t@,input@,fs,limit) ==>
            r.is_ok() && same(r.unwrap()@,fs),
))]
pub(super) fn decode<F: Fn(&[u8], &mut [u8]) -> Result<usize, Error>>(
    t: &[Entry],
    limit: usize,
    input: &[u8],
    expand: &F,
) -> Result<Vec<Field>, Error> {
    if input.len() > 65536 {
        return Err(Error::Limit);
    }
    let mut w = section(input)?;
    let mut fields = Vec::new();
    let mut used = 0;
    #[cfg(verus_only)]
    proof! {
        begin(t@,input@,fields@,input.len()-w.len());
        assert forall|fs: Seq<Field>| #[trigger] certificate(t@,input@,fs,limit) implies
            progress(t@,fields@,fs,w@,limit-used) by {
            assert(fs.skip(0) =~= fs);
            assert(fs.take(0) =~= fields@);
        }
    }
    #[cfg_attr(verus_only, verus_spec(
        invariant
            t.len() == 99, limit <= 65536, 2 <= input.len() <= 65536,
            input[0] == 0, input[1] < 128, w.len() + 2 <= input.len(),
            fields.len() <= 100, used == size(fields@), used <= limit,
            w@ == input@.skip(input.len()-w.len()),
            traced(t@,input@,fields@,input.len()-w.len()),
            forall|i:int| 0 <= i < fields.len() ==> len(item(#[trigger] fields@[i])) <= 8192,
            forall|d: &[u8], buf: &mut [u8]| buf.len() <= 8192 ==> #[trigger] expand.requires((d, buf)),
            forall|fs: Seq<Field>| #[trigger] certificate(t@,input@,fs,limit) ==>
                progress(t@,fields@,fs,w@,limit-used),
        decreases w.len(),
    ))]
    while !w.is_empty() {
        let left = limit - used;
        #[cfg(verus_only)]
        proof! {
            assert forall|fs: Seq<Field>| #[trigger] certificate(t@,input@,fs,limit) implies
                fields.len() < 100 && left >= 32 && raw(t@,w@).is_some()
                && len(raw(t@,w@).unwrap().0) <= 8192 && len(raw(t@,w@).unwrap().0) + 32 <= left by {
                let rest = fs.skip(fields.len() as int);
                assert(fits(t@,w@,rest,Seq::empty(),limit-used));
                assert(rest.len() > 0);
            }
        }
        if left < 32 || fields.len() == 100 {
            return Err(Error::Limit);
        }
        let room = (left - 32).min(8192);
        let (field, rest) = line(t, w, room, expand)?;
        let total = charge(
            used,
            fields.len(),
            field.name.len(),
            field.value.len(),
            limit,
        )
        .ok_or(Error::Limit)?;
        #[cfg(verus_only)]
        proof! {
            record(t@,input@,fields@,w@,field,rest@);
            assert(rest@ =~= input@.skip(input.len()-rest.len()));
            assert forall|fs: Seq<Field>| #[trigger] certificate(t@,input@,fs,limit) implies
                progress(t@,fields@.push(field),fs,rest@,limit-total) by {
                advance_field(t@,fields@,fs,w@,limit-used,field,rest@);
            }
        }
        #[cfg(verus_only)]
        proof_decl! { let ghost prev = fields@; }
        fields.push(field);
        used = total;
        w = rest;
        #[cfg(verus_only)]
        proof! {
            assert(fields@.drop_last() =~= prev);
            reveal_with_fuel(size, 2);
        }
    }
    #[cfg(verus_only)]
    proof! {
        assert forall|fs: Seq<Field>| #[trigger] certificate(t@,input@,fs,limit) implies same(fields@,fs) by {
            let rest = fs.skip(fields.len() as int);
            assert(fits(t@,w@,rest,Seq::empty(),limit-used));
            assert(rest.len() == 0);
            assert(fs.take(fields.len() as int) =~= fs);
        }
    }
    Ok(fields)
}
