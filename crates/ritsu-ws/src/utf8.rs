#[cfg(verus_only)]
use crate::{std_specs::*, text as lemma};
use std::str::from_utf8;
#[cfg(verus_only)]
use vstd::{prelude::*, utf8::*};

/// A sequence that is not UTF-8 and that no further byte can repair.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Invalid;

/// Validates text that arrives in arbitrary pieces.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug)]
pub(crate) struct Utf8 {
    // An incomplete sequence, always a valid prefix of one character.
    tail: [u8; 4],
    len: usize,
}

#[cfg(verus_only)]
verus! {
impl Utf8 {
    pub closed spec fn pending(&self) -> Seq<u8> { self.tail@.take(self.len as int) }
    pub closed spec fn wf(&self) -> bool { self.len <= 3 && lemma::tail(self.pending()) }
    pub open spec fn held(&self, s: &String) -> Seq<u8> { encode_utf8(s@) + self.pending() }
    pub proof fn status(&self, s: &String)
        requires self.wf(),
        ensures lemma::possible(self.held(s)), lemma::complete(self.held(s)) == (self.pending().len() == 0),
    {
        lemma::joined(s@,self.pending());
        lemma::classify(self.held(s));
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl Utf8 {
    #[cfg_attr(verus_only, verus_spec(r => ensures r.wf(), r.pending().len() == 0))]
    pub(crate) fn new() -> Self {
        let state = Self {
            tail: [0; 4],
            len: 0,
        };
        #[cfg(verus_only)]
        proof! { lemma::empty(); assert(state.pending() =~= Seq::<u8>::empty()); }
        state
    }

    /// Append the complete characters to `text` and keep an incomplete end.
    #[cfg_attr(verus_only, verus_spec(r => requires old(self).wf(), ensures ({
        let all = old(self).held(old(text)) + bytes@;
        &&& r.is_ok() == repairable(all)
        &&& r.is_ok() ==> final(self).wf() && final(self).held(final(text)) == all &&
            (valid_utf8(all) == (final(self).pending().len() == 0))
    })))]
    pub(crate) fn push(&mut self, bytes: &[u8], text: &mut String) -> Result<(), Invalid> {
        let mut rest = bytes;
        #[cfg(verus_only)]
        proof_decl! { let ghost all = self.held(text) + bytes@; }
        #[cfg_attr(verus_only, verus_spec(
            invariant self.wf(), self.held(text) + rest@ == all,
                all == old(self).held(old(text)) + bytes@,
            decreases rest.len(),
        ))]
        while self.len > 0 {
            if rest.is_empty() {
                #[cfg(verus_only)]
                proof! { assert(self.held(text) =~= all); lemma::joined(text@, self.pending()); }
                return Ok(());
            }
            #[cfg(verus_only)]
            proof_decl! { let ghost before = self.pending(); }
            let first = rest[0];
            rest = &rest[1..];
            // At most three bytes are incomplete, so the fourth fits.
            self.tail[self.len] = first;
            self.len += 1;
            #[cfg(verus_only)]
            proof! {
                assert(self.pending() =~= before.push(first));
                assert(self.held(text) + rest@ =~= all);
            }
            match from_utf8(&self.tail[..self.len]) {
                Ok(character) => {
                    #[cfg(verus_only)]
                    proof! { encode_utf8_concat(text@, character@); lemma::empty(); }
                    text.push_str(character);
                    self.len = 0;
                    #[cfg(verus_only)]
                    proof! { assert(self.pending() =~= Seq::<u8>::empty()); }
                }
                Err(error) => {
                    if error.error_len().is_some() {
                        #[cfg(verus_only)]
                        proof! {
                            encode_utf8_valid_utf8(text@);
                            lemma::prefix(encode_utf8(text@), self.pending(), rest@);
                            assert(!repairable(all));
                        }
                        return Err(Invalid);
                    }
                    #[cfg(verus_only)]
                    proof! {
                        let n = good(error) as int;
                        assert(self.pending().take(n) =~= before.take(n));
                        assert(n == 0);
                        lemma::suffix(self.pending(), n);
                        assert(self.pending().skip(0) =~= self.pending());
                        assert(self.wf());
                    }
                }
            }
        }
        #[cfg(verus_only)]
        proof! { assert(encode_utf8(text@) + rest@ =~= all); }
        match from_utf8(rest) {
            Ok(valid) => {
                #[cfg(verus_only)]
                proof! { encode_utf8_concat(text@, valid@); }
                text.push_str(valid);
            }
            Err(error) => {
                if error.error_len().is_some() {
                    #[cfg(verus_only)]
                    proof! {
                        encode_utf8_valid_utf8(text@);
                        lemma::prefix(encode_utf8(text@), rest@, Seq::empty());
                        assert(encode_utf8(text@) + rest@ + Seq::empty() =~= all);
                    }
                    return Err(Invalid);
                }
                let (valid, tail) = rest.split_at(error.valid_up_to());
                #[cfg(verus_only)]
                proof! { lemma::suffix(rest@, good(error) as int); }
                let Ok(prefix) = from_utf8(valid) else {
                    return Err(Invalid);
                };
                #[cfg(verus_only)]
                proof! { encode_utf8_concat(text@, prefix@); }
                text.push_str(prefix);
                self.tail[..tail.len()].copy_from_slice(tail);
                self.len = tail.len();
            }
        }
        #[cfg(verus_only)]
        proof! {
            assert(self.held(text) =~= all);
            lemma::joined(text@, self.pending());
        }
        Ok(())
    }

    /// Whether the text ends at a character boundary.
    #[cfg_attr(verus_only, verus_spec(r => requires self.wf(), ensures r == (self.pending().len() == 0)))]
    pub(crate) fn is_complete(&self) -> bool {
        self.len == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(parts: &[&[u8]]) -> Result<String, Invalid> {
        let (mut state, mut text) = (Utf8::new(), String::new());
        for part in parts {
            state.push(part, &mut text)?;
        }
        state.is_complete().then_some(text).ok_or(Invalid)
    }

    #[test]
    fn agrees_with_std_at_every_pair_of_splits() {
        let cases: [&[u8]; 12] = [
            b"",
            "a\u{e9}\u{20ac}\u{1f600}z".as_bytes(),
            "\u{7ff}\u{800}\u{ffff}\u{10000}\u{10ffff}".as_bytes(),
            b"\xc0\xaf",
            b"\xe0\x80\xaf",
            b"\xed\xa0\x80",
            b"\xf4\x90\x80\x80",
            b"\xf0\x80\x80\x80",
            b"ok\x80",
            b"\xe2\x82",
            b"\xf0\x9f\x98",
            b"\xff",
        ];
        for bytes in cases {
            let expected = from_utf8(bytes).map(String::from).map_err(|_| Invalid);
            for a in 0..=bytes.len() {
                for b in a..=bytes.len() {
                    let parts = [&bytes[..a], &bytes[a..b], &bytes[b..]];
                    assert_eq!(feed(&parts), expected, "{bytes:x?} at {a} and {b}");
                }
            }
        }
    }

    #[test]
    fn rejects_at_the_first_impossible_byte() {
        let (mut state, mut text) = (Utf8::new(), String::new());
        assert_eq!(state.push(b"\xed", &mut text), Ok(()));
        // A surrogate is already certain here, before the third byte.
        assert_eq!(state.push(b"\xa0", &mut text), Err(Invalid));
    }
}
