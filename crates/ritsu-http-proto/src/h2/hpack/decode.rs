use super::bits::{self, Error, Tree};
use super::bounds::{append, insert, integer, lookup, updates, Arena};
#[cfg(verus_only)]
use super::bounds::{bytes, charge_of, cost, parsed, size, Field, Item};
#[cfg(verus_only)]
use super::{
    change, history, instruction,
    round_trip::{advance, needed, ready, start, track},
};
#[cfg(verus_only)]
use vstd::prelude::*;

pub(super) type Fixed = [(&'static [u8], &'static [u8]); 61];

/// The block's role selects its decoded size budget.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy)]
pub enum Block {
    /// Request or response head, up to 64 KiB including field overhead.
    Head,
    /// Trailing fields, up to 8 KiB including field overhead.
    Trailers,
}

#[cfg_attr(verus_only, verus_verify)]
impl Block {
    #[cfg_attr(verus_only, verus_spec(n => ensures n == budget(self)))]
    pub(crate) fn limit(self) -> usize {
        match self {
            Self::Head => 65536,
            Self::Trailers => 8192,
        }
    }
}

/// Connection-local decoding context. The advertised table maximum is fixed
/// at 4096 bytes; the peer may select a smaller size at a block boundary.
#[cfg_attr(verus_only, verus_verify)]
pub struct Decoder {
    pub(super) entries: Arena,
    pub(super) spare: Arena,
    pub(super) scratch: Arena,
    pub(super) used: usize,
    pub(super) limit: usize,
    pub(super) failure: Option<Error>,
}

#[cfg(verus_only)]
verus! {
    pub open spec fn budget(b: Block) -> nat {
        match b { Block::Head => 65536, Block::Trailers => 8192 }
    }

    pub(super) open spec fn valid(d: Decoder) -> bool {
        d.entries.valid() && d.used == bytes(d.entries@) && d.used <= d.limit <= 4096
    }

    pub(super) open spec fn unchanged(d: Decoder, before: Decoder) -> bool {
        d.entries@ == before.entries@ && d.used == before.used && d.limit == before.limit &&
            d.failure == before.failure
    }

    #[verifier::opaque]
    pub(super) open spec fn text(tree: Tree, s: Seq<u8>, room: nat) -> Option<(Seq<u8>, Seq<u8>)> {
        let p = parsed(s, 127);
        if p.is_none() { None } else {
            let (len, k) = p.unwrap();
            let data = s.skip(k as int).take(len as int);
            let rest = s.skip(k as int).skip(len as int);
            if k + len > s.len() { None }
            else if (s[0] & 128u8) == 0 {
                if len <= room { Some((data, rest)) } else { None }
            } else {
                match bits::scan(tree, data, 0, 8, 0, 0, true, Seq::empty(), room) {
                    Ok(v) => Some((v, rest)), Err(_) => None,
                }
            }
        }
    }

    pub(super) open spec fn decoded(fields: Seq<Item>, b: Block) -> bool {
        fields.len() <= 100 && bytes(fields) <= budget(b) &&
            forall|i: int| 0 <= i < fields.len() ==> charge_of(#[trigger] fields[i]) <= 8224
    }

    pub(super) open spec fn bounded(fields: Seq<Field>, b: Block) -> bool {
        fields.len() <= 100 && size(fields) <= budget(b) &&
            forall|i: int| 0 <= i < fields.len() ==> cost(#[trigger] fields[i]) <= 8224
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl Decoder {
    #[cfg_attr(verus_only, verus_spec(d => ensures valid(d), d.failure.is_none(), d.entries@.len() == 0, d.limit == 4096))]
    pub(super) fn new() -> Self {
        Self {
            entries: Arena::new(),
            spare: Arena::new(),
            scratch: Arena::new(),
            used: 0,
            limit: 4096,
            failure: None,
        }
    }

    #[cfg_attr(verus_only, verus_spec(r =>
        requires valid(*old(self)),
        ensures valid(*final(self)),
            old(self).failure.is_some() ==> *final(self) == *old(self) && r == Err(old(self).failure.unwrap()),
            old(self).failure.is_none() && needed(*fixed, block, input@) ==>
                r.is_ok() && unchanged(*final(self), *old(self)) && track(*fixed, block, input@, r.unwrap()@, Seq::empty()),
            match r {
                Ok(v) => final(self).failure.is_none() && input.len() <= 65536 && v.valid() && decoded(v@, block) &&
                    history(*old(self), input@, *fixed, *tree, block, v@, Seq::empty(), final(self).entries@, final(self).limit),
                Err(e) => final(self).failure == Some(e),
            },
    ))]
    pub(super) fn block(
        &mut self,
        block: Block,
        input: &[u8],
        fixed: &Fixed,
        tree: &Tree,
    ) -> Result<Arena, Error> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        let result = self.fields(block, input, fixed, tree);
        if let Err(e) = result {
            self.failure = Some(e);
        }
        result
    }

    #[cfg_attr(verus_only, verus_spec(r =>
        requires valid(*old(self)),
        ensures valid(*final(self)), final(self).failure == old(self).failure,
            needed(*fixed, block, input@) ==> r.is_ok() && unchanged(*final(self), *old(self)) &&
                track(*fixed, block, input@, r.unwrap()@, Seq::empty()),
            r.is_ok() ==> input.len() <= 65536 && r.unwrap().valid() && decoded(r.unwrap()@, block) &&
                history(*old(self), input@, *fixed, *tree, block, r.unwrap()@, Seq::empty(), final(self).entries@, final(self).limit),
    ))]
    fn fields(
        &mut self,
        block: Block,
        input: &[u8],
        fixed: &Fixed,
        tree: &Tree,
    ) -> Result<Arena, Error> {
        #[cfg(verus_only)]
        proof! { start(*fixed, *tree, block, input@, self.limit); }
        if input.len() > 65536 {
            return Err(Error::Limit);
        }
        let mut wire = updates(&mut self.entries, &mut self.used, &mut self.limit, input)
            .ok_or(Error::Compression)?;
        let mut fields = Arena::new();
        core::mem::swap(&mut fields, &mut self.scratch);
        fields.clear();
        let mut used = 0;
        let mut scratch = [0; 8192];
        #[cfg_attr(verus_only, verus_spec(
            invariant valid(*self), self.failure == old(self).failure, wire.len() <= input.len() <= 65536,
                fields.valid(), fields.text.len() <= used, used == bytes(fields@), decoded(fields@, block),
                needed(*fixed, block, input@) ==>
                    unchanged(*self, *old(self)) && track(*fixed, block, input@, fields@, wire@),
                history(*old(self), input@, *fixed, *tree, block, fields@, wire@, self.entries@, self.limit),
            decreases wire.len(),
        ))]
        while !wire.is_empty() {
            #[cfg(verus_only)]
            proof_decl! {
                let ghost s = wire@;
                let ghost before = self.entries@;
            }
            let tag = wire[0];
            #[cfg(verus_only)]
            proof! {
                if needed(*fixed, block, input@) {
                    ready(*fixed, *tree, block, input@, fields@, s);
                }
                assert((tag & 0xe0u8 == 0x20) == (32 <= tag < 64)) by (bit_vector);
            }
            if tag & 0xe0 == 0x20 {
                return Err(Error::Compression);
            }
            let left = block.limit() - used;
            if fields.len() >= 100 || left < 32 {
                return Err(Error::Limit);
            }
            let room = (left - 32).min(scratch.len());
            let indexed = tag >= 128;
            let add = tag & 0xc0 == 0x40;
            let never = tag & 0xf0 == 0x10;
            #[cfg(verus_only)]
            proof! {
                assert((tag & 0xc0u8 == 0x40) == (64 <= tag < 128)) by (bit_vector);
                assert((tag & 0xf0u8 == 0x10) == (16 <= tag < 32)) by (bit_vector);
                assert(room == super::allowance(block, fields@));
                assert(room <= 8192);
            }
            let (name, value) = if indexed {
                lookup(number(&mut wire, 127)?, &self.entries, fixed).ok_or(Error::Compression)?
            } else {
                let index = number(&mut wire, if add { 63 } else { 15 })?;
                let (name, rest) = if index == 0 {
                    string(&mut wire, &mut scratch[..room], tree)?
                } else {
                    let name = lookup(index, &self.entries, fixed)
                        .ok_or(Error::Compression)?
                        .0;
                    let remaining = room.checked_sub(name.len()).ok_or(Error::Limit)?;
                    (name, &mut scratch[..remaining])
                };
                (name, string(&mut wire, rest, tree)?.0)
            };
            if !append(&mut fields, &mut used, block.limit(), name, value, never) {
                return Err(Error::Limit);
            }
            #[cfg(verus_only)]
            proof! {
                assert(instruction(*fixed, *tree, before, s, room as nat, fields@.last(), wire@));
                if needed(*fixed, block, input@) {
                    advance(*fixed, *tree, block, input@, fields@, before, s, wire@);
                }
                assert forall|j: int| 0 <= j < fields@.len() implies charge_of(#[trigger] fields@[j]) <= 8224 by {
                    if j < fields@.len() - 1 {
                        assert(fields@[j] == fields@.drop_last()[j]);
                    } else {
                        assert(fields@[j] == fields@.last());
                    }
                }
            }
            if add {
                // The name may refer to an entry this insertion will evict.
                insert(
                    &mut self.entries,
                    &mut self.spare,
                    &mut self.used,
                    self.limit,
                    fields.get(fields.len() - 1),
                );
            }
            #[cfg(verus_only)]
            proof! {
                assert(change(before, self.entries@, self.limit, tag, fields@.last()));
                assert(history(*old(self), input@, *fixed, *tree, block, fields@.drop_last(), s, before, self.limit));
                super::extend(*old(self), input@, *fixed, *tree, block, fields@, wire@, self.entries@, self.limit,
                    s, before, room as nat);
            }
        }
        #[cfg(verus_only)]
        proof! { assert(wire@ =~= Seq::<u8>::empty()); }
        Ok(fields)
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures r.is_ok() == parsed((*old(input))@, mask).is_some(),
        r.is_ok() ==> final(input).len() < old(input).len() &&
        (*final(input))@ == (*old(input))@.skip(old(input).len() - final(input).len()) &&
        parsed((*old(input))@, mask) == Some((r.unwrap(), (old(input).len() - final(input).len()) as usize)),
))]
fn number(input: &mut &[u8], mask: u8) -> Result<usize, Error> {
    let (n, len) = integer(input, mask).ok_or(Error::Compression)?;
    *input = &input[len..];
    Ok(n)
}

// Raw strings borrow the input. Both forms debit decoded space before
// proceeding to the next string, without allocating for an untrusted length.
#[cfg_attr(verus_only, verus_spec(r =>
    requires old(input).len() <= 65536,
    ensures r.is_ok() == text(*tree, (*old(input))@, old(room)@.len()).is_some(),
        r.is_ok() ==> final(input).len() < old(input).len() &&
        r.unwrap().0.len() + r.unwrap().1.len() == old(room).len() &&
        text(*tree, (*old(input))@, old(room)@.len()) == Some((r.unwrap().0@, (*final(input))@)),
))]
fn string<'a, 'wire: 'a>(
    input: &mut &'wire [u8],
    room: &'a mut [u8],
    tree: &Tree,
) -> Result<(&'a [u8], &'a mut [u8]), Error> {
    #[cfg(verus_only)]
    proof! { reveal(text); }
    let compressed = input.first().ok_or(Error::Compression)? & 128 != 0;
    let len = number(input, 127)?;
    let (data, rest) = input.split_at_checked(len).ok_or(Error::Compression)?;
    *input = rest;
    if compressed {
        let written = bits::decode(tree, data, room)?;
        let (decoded, free) = room.split_at_mut(written);
        Ok((decoded, free))
    } else {
        Ok((data, room.get_mut(len..).ok_or(Error::Limit)?))
    }
}
