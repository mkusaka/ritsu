//! Length fields, in wire order, including every empty comma component.
#[cfg(verus_only)]
use super::{
    framing::field_number,
    packed::{fields, same, stripped, token, valid},
};
use super::{
    framing::{boundary, coding_step, consistent, number, Boundary, Coding},
    packed::{is_token, matches_name, trim, Entries},
    parse::{Framing, ParseError},
};
#[cfg(verus_only)]
use vstd::{prelude::*, string::StringSliceAdditionalSpecFns};

#[cfg(verus_only)]
verus! {
pub open spec fn comma(s: Seq<u8>) -> nat
    decreases s.len(),
{
    if s.len() == 0 || s[0] == 44 { 0 } else { 1 + comma(s.skip(1)) }
}
pub open spec fn parts(s: Seq<u8>) -> Seq<Seq<u8>>
    decreases s.len(),
{
    let i = comma(s) as int;
    seq![stripped(s.take(i))] + if i < s.len() { parts(s.skip(i+1)) } else { Seq::empty() }
}
pub open spec fn list(fs: Seq<(Seq<u8>, Seq<u8>)>, key: Seq<u8>) -> Seq<Seq<u8>>
    decreases fs.len(),
{
    if fs.len() == 0 { Seq::empty() } else {
        let first = if same(fs[0].0, key) { parts(fs[0].1) } else { Seq::empty() };
        first + list(fs.skip(1), key)
    }
}
pub(super) open spec fn fixed(out:Result<Option<Framing>, ParseError>, n:u64) -> bool { out == Ok(Some(Framing::Length(n))) }
pub(super) open spec fn unanimous(xs: Seq<Seq<u8>>, n: u64) -> bool {
    xs.len() > 0 && forall|i:int| 0 <= i < xs.len() ==> field_number(#[trigger] xs[i]) == Some(n)
}
pub open spec fn cl_key() -> Seq<u8> { "content-length".spec_bytes() }
pub open spec fn te_key() -> Seq<u8> { "transfer-encoding".spec_bytes() }
pub(super) proof fn key_sizes()
    ensures cl_key().len() == 14, te_key().len() == 17,
{
    reveal_strlit("content-length"); reveal_strlit("transfer-encoding");
    broadcast use vstd::string::is_ascii_spec_bytes;
    assert("content-length".is_ascii() && "transfer-encoding".is_ascii());
}
pub open spec fn cl(s: Seq<u8>) -> Seq<Seq<u8>> { list(fields(s), cl_key()) }
pub open spec fn te(s: Seq<u8>) -> Seq<Seq<u8>> { list(fields(s), te_key()) }
pub open spec fn chunked(xs: Seq<Seq<u8>>) -> bool { xs.len() == 1 && same(xs[0], "chunked".spec_bytes()) }
}

#[cfg_attr(verus_only, verus_verify)]
struct Items<'a> {
    entries: Entries<'a>,
    pending: Option<&'a [u8]>,
}

#[cfg(verus_only)]
verus! {
impl<'a> Items<'a> {
    spec fn remaining(self, key: Seq<u8>) -> Seq<Seq<u8>> {
        (match self.pending { Some(s) => parts(s@), None => Seq::empty() }) + list(fields(self.entries.0@), key)
    }
}
}

impl<'a> Items<'a> {
    #[cfg_attr(verus_only, verus_spec(out =>
        requires valid(old(self).entries.0@),
        ensures valid(final(self).entries.0@), match out {
            None => old(self).remaining(key@).len() == 0,
            Some(item) => old(self).remaining(key@) == seq![item@] + final(self).remaining(key@),
        },
    ))]
    fn next(&mut self, key: &[u8]) -> Option<&'a [u8]> {
        #[cfg_attr(verus_only, verus_spec(
            invariant valid(self.entries.0@), self.remaining(key@) == old(self).remaining(key@),
            decreases self.entries.0.len(),
        ))]
        while self.pending.is_none() {
            #[cfg(verus_only)]
            proof_decl! { let ghost before = fields(self.entries.0@); }
            let (_, name, value) = self.entries.split()?;
            #[cfg(verus_only)]
            proof! {
                assert(before[0] == (name@, value@));
                assert(before.skip(1) =~= fields(self.entries.0@));
                assert(list(before, key@) =~= (if same(name@, key@) { parts(value@) } else { Seq::empty() }) + list(fields(self.entries.0@), key@));
            }
            if matches_name(name, key) {
                self.pending = Some(value);
            }
        }
        #[expect(
            clippy::unwrap_used,
            reason = "the loop only exits normally with a pending value"
        )]
        let s = self.pending.unwrap();
        let mut i = 0;
        #[cfg(verus_only)]
        proof! { assert(s@.skip(0) =~= s@); }
        #[cfg_attr(verus_only, verus_spec(
            invariant i <= s.len(), comma(s@) == i + comma(s@.skip(i as int)),
            decreases s.len() - i,
        ))]
        while i < s.len() && s[i] != b',' {
            #[cfg(verus_only)]
            proof! { assert(s@.skip(i as int).skip(1) =~= s@.skip(i+1)); }
            i += 1;
        }
        self.pending = if i < s.len() { Some(&s[i + 1..]) } else { None };
        let item = trim(&s[..i]);
        #[cfg(verus_only)]
        proof! {
            assert(i == comma(s@));
            assert(old(self).remaining(key@) =~= seq![item@] + self.remaining(key@));
        }
        Some(item)
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires valid(entries.0@),
    ensures (out == Ok(None)) == (cl(entries.0@).len() == 0),
        forall|n:u64| (out == Ok(Some(n))) <==> #[trigger] unanimous(cl(entries.0@), n),
))]
fn content_length(entries: Entries<'_>) -> Result<Option<u64>, ParseError> {
    let mut items = Items {
        entries,
        pending: None,
    };
    let mut length = None;
    #[cfg(verus_only)]
    proof_decl! { let ghost xs = cl(entries.0@); let ghost mut i = 0int; }
    #[cfg(verus_only)]
    proof! { assert(items.remaining(cl_key()) =~= xs.skip(0)); }
    #[cfg_attr(verus_only, verus_spec(
        invariant valid(items.entries.0@), xs == cl(entries.0@), 0 <= i <= xs.len(), length.is_some() == (i > 0),
            items.remaining(cl_key()) == xs.skip(i),
            forall|j:int| 0 <= j < i ==> field_number(#[trigger] xs[j]) == length,
        decreases xs.len() - i,
    ))]
    loop {
        let item = match items.next("content-length".as_bytes()) {
            Some(item) => item,
            None => {
                return Ok(length);
            }
        };
        #[cfg(verus_only)]
        proof! {
            assert(xs.skip(i) == seq![item@] + items.remaining(cl_key()));
            assert(xs.skip(i)[0] == item@);
            assert(i < xs.len() && xs[i] == item@);
            assert(items.remaining(cl_key()) =~= xs.skip(i).skip(1));
            assert(xs.skip(i).skip(1) =~= xs.skip(i+1));
        }
        let value = number(item, 10).ok_or(ParseError::InvalidContentLength)?;
        if !consistent(length, value) {
            #[cfg(verus_only)]
            proof! { assert(field_number(xs[0]) == length); }
            return Err(ParseError::ConflictingContentLength);
        }
        length = Some(value);
        #[cfg(verus_only)]
        proof! {
            assert forall|j:int| 0 <= j < i+1 implies field_number(#[trigger] xs[j]) == length by {
                if j >= i { assert(j == i); }
            }
            i = i + 1;
        }
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures ({ let chunk = same(item@, "chunked".spec_bytes());
        &&& out != Coding::Start
        &&& (out == Coding::Chunked) == (state == Coding::Start && chunk)
        &&& (out == Coding::Unsupported) == (state == Coding::Other && chunk)
        &&& (out == Coding::Invalid) == ((!chunk && !token(item@)) || (state != Coding::Start && state != Coding::Other))
    }),
))]
fn coding(state: Coding, item: &[u8]) -> Coding {
    let chunked = matches_name(item, "chunked".as_bytes());
    coding_step(state, chunked || is_token(item), chunked)
}

// The common unframed head needs only one traversal of its packed fields.
// Leave both ordered folds unchanged from the first length or coding field.
#[cfg_attr(verus_only, verus_spec(out =>
    requires valid(entries.0@),
    ensures valid(out.0@), cl(out.0@) == cl(entries.0@), te(out.0@) == te(entries.0@),
))]
fn framing_suffix(entries: Entries<'_>) -> Entries<'_> {
    let mut rest = entries;
    #[cfg_attr(verus_only, verus_spec(
        invariant valid(rest.0@), cl(rest.0@) == cl(entries.0@), te(rest.0@) == te(entries.0@),
        decreases rest.0.len(),
    ))]
    loop {
        let before = rest;
        let Some((_, name, _value)) = rest.split() else {
            return rest;
        };
        if matches_name(name, "content-length".as_bytes())
            || matches_name(name, "transfer-encoding".as_bytes())
        {
            return before;
        }
        #[cfg(verus_only)]
        proof! {
            let fs = fields(before.0@);
            assert(fs[0] == (name@, _value@));
            assert(fs.skip(1) =~= fields(rest.0@));
            assert(cl(before.0@) == cl(rest.0@));
            assert(te(before.0@) == te(rest.0@));
        }
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires valid(entries.0@),
    ensures (out == Ok(None)) == (cl(entries.0@).len() == 0 && te(entries.0@).len() == 0),
        (out == Ok(Some(Framing::Chunked))) == (cl(entries.0@).len() == 0 && !legacy && chunked(te(entries.0@))),
        forall|n:u64| (#[trigger] fixed(out, n)) == (te(entries.0@).len() == 0 && unanimous(cl(entries.0@), n)),
        out != Ok(Some(Framing::UntilClose)),
))]
pub(super) fn declared(entries: Entries<'_>, legacy: bool) -> Result<Option<Framing>, ParseError> {
    let suffix = framing_suffix(entries);
    let length = content_length(suffix)?;
    let mut items = Items {
        entries: suffix,
        pending: None,
    };
    #[cfg(verus_only)]
    proof_decl! { let ghost xs = te(entries.0@); }
    #[cfg(verus_only)]
    proof! { assert(items.remaining(te_key()) =~= xs); }
    let mut next = items.next("transfer-encoding".as_bytes());
    match boundary(length, next.is_some(), legacy) {
        Boundary::Plain => {
            return match length {
                Some(n) => Ok(Some(Framing::Length(n))),
                None => Ok(None),
            }
        }
        Boundary::Ambiguous => return Err(ParseError::AmbiguousLength),
        Boundary::InvalidVersion => return Err(ParseError::InvalidTransferEncoding),
        Boundary::CheckCoding => (),
    }
    let mut state = Coding::Start;
    #[cfg(verus_only)]
    proof_decl! { let ghost mut i = 0int; }
    #[cfg_attr(verus_only, verus_spec(
        invariant valid(items.entries.0@), xs == te(entries.0@), cl(entries.0@).len() == 0, !legacy,
            0 <= i <= xs.len(), xs.len() > 0,
            (state == Coding::Start) == (i == 0),
            (state == Coding::Chunked) == (i == 1 && same(xs[0], "chunked".spec_bytes())),
            match next { None => i == xs.len(), Some(t) => i < xs.len() && t@ == xs[i]
                && items.remaining(te_key()) == xs.skip(i+1) },
        decreases xs.len() - i,
    ))]
    while next.is_some() {
        #[expect(
            clippy::unwrap_used,
            reason = "the loop condition verifies next is Some"
        )]
        let token = next.unwrap();
        state = coding(state, token);
        if matches!(state, Coding::Invalid) {
            return Err(ParseError::InvalidTransferEncoding);
        }
        next = items.next("transfer-encoding".as_bytes());
        #[cfg(verus_only)]
        proof! {
            i = i + 1;
            if let Some(t) = next {
                assert(xs.skip(i) == seq![t@] + items.remaining(te_key()));
                assert(xs.skip(i)[0] == t@);
                assert(xs[i] == t@);
                assert(items.remaining(te_key()) =~= xs.skip(i).skip(1));
                assert(xs.skip(i).skip(1) =~= xs.skip(i+1));
            }
        }
    }
    #[cfg(verus_only)]
    proof! { assert(i == xs.len()); assert((state == Coding::Chunked) == chunked(xs)); }
    match state {
        Coding::Chunked => Ok(Some(Framing::Chunked)),
        Coding::Unsupported => Err(ParseError::UnsupportedTransferEncoding),
        _ => Err(ParseError::InvalidTransferEncoding),
    }
}
