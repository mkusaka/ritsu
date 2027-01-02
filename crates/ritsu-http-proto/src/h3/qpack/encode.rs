use super::bounds::{charge, Field};
use super::line::Entry;
use super::number::emit;
use super::Error;
#[cfg(verus_only)]
use super::{bounds::size, line::*, number::prefix, spec::*};
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_spec(
    requires t.len() == 99, len(item(*f)) <= 8192, old(out).len() + len(item(*f)) + 32 <= 65538,
    ensures old(out).len() < final(out).len() <= old(out).len() + len(item(*f)) + 6,
        final(out)@.take(old(out).len() as int) == old(out)@,
        emitted(t@, item(*f), final(out)@.skip(old(out).len() as int)),
        f.sensitive ==> final(out).len() > old(out).len() && 48 <= final(out)@[old(out).len() as int] <= 55,
))]
fn write(t: &[Entry], f: &Field, out: &mut Vec<u8>) {
    if !f.sensitive {
        let mut i = 0;
        #[cfg_attr(verus_only, verus_spec(
            invariant i <= t.len(), t.len() == 99, out@ == old(out)@, !f.sensitive,
                old(out).len() + len(item(*f)) + 32 <= 65538,
            decreases t.len() - i,
        ))]
        while i < t.len() {
            let (name, value) = t[i];
            if name == f.name.as_slice() && value == f.value.as_slice() {
                emit(out, 192, 63, i);
                #[cfg(verus_only)]
                proof! {
                    assert(name@ =~= f.name@);
                    assert(value@ =~= f.value@);
                    assert(indexed(t@, item(*f), i as int));
                    assert(out@.skip(old(out).len() as int) =~= prefix(192,63,i as nat));
                    assert(out@.take(old(out).len() as int) =~= old(out)@);
                }
                return;
            }
            i += 1;
        }
    }
    emit(out, if f.sensitive { 48 } else { 32 }, 7, f.name.len());
    out.extend_from_slice(&f.name);
    emit(out, 0, 127, f.value.len());
    out.extend_from_slice(&f.value);
    #[cfg(verus_only)]
    proof! {
        assert(out@.take(old(out).len() as int) =~= old(out)@);
        assert(out@.skip(old(out).len() as int) =~= literal(item(*f)));
        line_inverse(t@, item(*f), literal(item(*f)), Seq::empty());
    }
}

#[cfg_attr(verus_only, verus_verify(spinoff_prover))]
#[cfg_attr(verus_only, verus_spec(r =>
    requires t.len() == 99, limit <= 65536,
    ensures bounded(fields@,limit) ==> r.is_ok(),
        r.is_ok() ==> certificate(t@, r.unwrap()@, fields@, limit),
))]
pub(super) fn encode(t: &[Entry], limit: usize, fields: &[Field]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    out.push(0);
    out.push(0);
    let mut used = 0;
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant t.len() == 99, limit <= 65536, i <= fields.len(), i <= 100,
            used == size(fields@.take(i as int)),
            used <= limit, 2 <= out.len() <= used + 2, i > 0 ==> out.len() <= used,
            out@[0] == 0, out@[1] == 0,
            forall|tail: Bytes| #[trigger] fits(t@,out@.skip(2)+tail,fields@.take(i as int),tail,used as int),
        decreases fields.len() - i,
    ))]
    while i < fields.len() {
        let f = &fields[i];
        #[cfg(verus_only)]
        proof! {
            prefix_size(fields@,i+1);
            assert(fields@.take(i+1).drop_last() =~= fields@.take(i as int));
            assert(fields@.take(i+1).last() == *f);
            reveal_with_fuel(size, 2);
        }
        let total = charge(used, i, f.name.len(), f.value.len(), limit).ok_or(Error::Limit)?;
        #[cfg(verus_only)]
        proof_decl! { let ghost before = out@; }
        write(t, f, &mut out);
        #[cfg(verus_only)]
        proof! {
            let part = out@.skip(before.len() as int);
            assert(out@ =~= before + part);
            assert(out@[0] == before[0] && out@[1] == before[1]);
            assert(fields@.take(i+1) =~= fields@.take(i as int).push(*f));
            assert forall|tail: Bytes| #[trigger] fits(t@,out@.skip(2)+tail,fields@.take(i+1),tail,total as int) by {
                line_inverse(t@,item(*f),part,tail);
                assert(out@.skip(2)+tail =~= before.skip(2)+(part+tail));
                assert(fits(t@,before.skip(2)+(part+tail),fields@.take(i as int),part+tail,used as int));
                join(t@,out@.skip(2)+tail,fields@.take(i as int),part+tail,*f,tail,used as int);
            }
        }
        used = total;
        i += 1;
    }
    #[cfg(verus_only)]
    proof! {
        assert(fields@.take(i as int) =~= fields@);
        assert(out@.skip(2) + Seq::empty() =~= out@.skip(2));
        assert(fits(t@,out@.skip(2)+Seq::empty(),fields@.take(i as int),Seq::empty(),used as int));
        more_room(t@,out@.skip(2),fields@,used as int,limit as int);
    }
    Ok(out)
}
