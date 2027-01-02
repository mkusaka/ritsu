//! Storage for the head and trailer scanners.
use super::{fmt, prefix, trim, Entries, Headers, InvalidHeader, PREFIX};
#[cfg(verus_only)]
use crate::packed::{fields, valid};
#[cfg(feature = "alloc")]
use alloc::{boxed::Box, vec::Vec};
#[cfg(verus_only)]
use vstd::prelude::*;

impl Headers {
    #[cfg_attr(verus_only, verus_spec(result =>
        requires old(self).wf(), old(self).end == old(self).text.len(),
            12 + name.len() + raw.len() <= usize::MAX,
        ensures result.is_err() ==> *final(self) == *old(self),
            result.is_ok() ==> final(self).wf() && final(self).end == final(self).text.len()
                && crate::collect::text_value(crate::packed::stripped(raw@))
                && fields(final(self).raw_bytes()) == fields(old(self).raw_bytes()).push((name@,crate::packed::stripped(raw@))),
    ))]
    pub(super) fn append_bytes(&mut self, name: &[u8], raw: &[u8]) -> Result<(), InvalidHeader> {
        let value = trim(raw);
        if !crate::collect::valid_value(value) {
            return Err(InvalidHeader::Value);
        }
        #[cfg(verus_only)]
        proof! { assert(crate::collect::text_value(value@)); }
        let size = PREFIX + name.len() + value.len();
        let Some(prefix) = prefix(size, name.len(), value.len()) else {
            return Err(InvalidHeader::Value);
        };
        self.materialize();
        self.text.reserve(size);
        self.text.extend_from_slice(&prefix);
        self.text.extend_from_slice(name);
        self.text.extend_from_slice(value);
        self.end = self.text.len();
        #[cfg(verus_only)]
        proof! {
            broadcast use super::selection::storage, super::selection::well_formed;
            let e = prefix@ + name@ + value@;
            assert(self.text@ =~= old(self).text@ + e);
            assert(e.take(12) =~= prefix@);
            assert(e.subrange(12, 12 + name.len()) =~= name@);
            assert(e.skip(e.len() - value.len()) =~= value@);
            super::super::record(e, prefix@, (name@,value@));
            assert(old(self).raw_bytes() =~= old(self).text@);
            assert(self.raw_bytes() =~= old(self).raw_bytes() + e);
            super::super::append_fields(old(self).raw_bytes(), e);
            assert(fields(self.raw_bytes()) =~= fields(old(self).raw_bytes()).push((name@,value@)));
        }
        Ok(())
    }

    /// As [iter](Self::iter), without looking at the names.
    #[cfg_attr(verus_only, verus_spec(out => requires self.wf(), ensures out.0@ == self.raw_bytes(), valid(out.0@)))]
    pub(crate) fn raw(&self) -> Entries<'_> {
        Entries(self.bytes())
    }
}

/// Collects a received line behind the complete entries. It becomes an entry
/// where it is. Before the first field, the buffer holds the start line.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Incoming {
    headers: Headers,
    /// Where the current line began.
    line: usize,
    fields: usize,
}

/// Lengths only. The text can hold a credential.
impl fmt::Debug for Incoming {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Incoming")
            .field("headers", &self.headers)
            .field("line", &self.line().len())
            .finish()
    }
}

#[cfg(verus_only)]
verus! {
broadcast use {super::selection::storage, super::selection::well_formed};
impl Incoming {
    pub(crate) closed spec fn content(&self) -> Seq<u8> { self.headers.text@ }
    pub(crate) closed spec fn base(&self) -> usize { self.line }
    pub(crate) closed spec fn records(&self) -> Seq<u8> { self.headers.raw_bytes() }
    pub(crate) open spec fn entries(&self) -> Seq<(Seq<u8>,Seq<u8>)> { fields(self.records()) }
    pub(crate) open spec fn partial(&self) -> Seq<u8> { self.content().skip(self.base() as int) }
    pub(crate) open spec fn committed(&self, after: Self, limit: usize, out: Result<&[u8], crate::parse::ParseError>) -> bool {
        let d = crate::collect::decision(self.partial(),self.entries().len() as int,limit);
        match out {
            Err(e) => d == Err(e) && self.content() == after.content() && self.count() == after.count() && self.base() == after.base(),
            Ok(k) => d.is_ok() && d.unwrap().0 == k@ && after.entries() == self.entries().push(d.unwrap())
                && after.partial() == Seq::<u8>::empty() && after.base() == self.base()+crate::collect::size(self.partial()),
        }
    }
    pub(crate) closed spec fn count(&self) -> usize { self.fields }
    pub(crate) open spec fn empty(&self) -> bool { self.wf(false) && self.content().len()==0 && self.count()==0 }
    pub(crate) closed spec fn packed(&self) -> bool {
        self.headers.end <= self.headers.text.len() && self.headers.wf()
    }
    pub(crate) closed spec fn end(&self) -> usize { self.headers.end }
    pub(crate) open spec fn wf(&self, started: bool) -> bool {
        &&& self.packed() && self.base() <= self.content().len()
        &&& self.count() == self.entries().len()
        &&& if started { self.base() == self.end() + 12 } else { self.base() == 0 && self.end() == 0 }
    }
}
}
#[cfg_attr(verus_only, verus_verify)]
impl Incoming {
    #[cfg_attr(verus_only, verus_spec(out => ensures out.empty()))]
    pub(crate) fn new() -> Self {
        Self {
            headers: Headers {
                text: Vec::new(),
                end: 0,
                sensitive: Box::default(),
            },
            line: 0,
            fields: 0,
        }
    }
}
impl Incoming {
    /// The buffer for a scanner, and the limit that keeps this line within
    /// the given one.
    #[cfg_attr(verus_only, verus_spec(out => ensures out.0@ == old(self).content(), final(self).content() == final(out.0)@,
        out.1 == if old(self).base()+limit <= usize::MAX { (old(self).base()+limit) as usize } else { usize::MAX },
        final(self).base() == old(self).base(), final(self).count() == old(self).count(),
        final(out.0)@.len() >= out.0@.len() && final(out.0)@.take(out.0@.len() as int) == out.0@ && old(self).packed() ==> final(self).records() == old(self).records(),
        forall|started:bool| old(self).wf(started) && final(out.0)@.len() >= out.0@.len() && final(out.0)@.take(out.0@.len() as int) == out.0@ ==> final(self).wf(started)))]
    pub(crate) fn target(&mut self, limit: usize) -> (&mut Vec<u8>, usize) {
        #[cfg(verus_only)]
        proof! {
            let b = self.headers.text@;
            let n = self.headers.end as int;
            assert forall|s:Seq<u8>| n <= b.len() <= s.len() && #[trigger] s.take(b.len() as int) == b implies s.take(n) == b.take(n) by {
                assert(s.take(n) =~= s.take(b.len() as int).take(n));
            }
        }
        let limit = self.line.saturating_add(limit);
        (&mut self.headers.text, limit)
    }

    /// The current line so far.
    #[cfg_attr(verus_only, verus_spec(out => requires self.base() <= self.content().len(), ensures out@ == self.content().skip(self.base() as int)))]
    pub(crate) fn line(&self) -> &[u8] {
        &self.headers.text[self.line..]
    }

    /// True before anything was received.
    #[cfg_attr(verus_only, verus_spec(out => ensures out == (self.content().len() == 0)))]
    pub(crate) fn is_empty(&self) -> bool {
        self.headers.text.is_empty()
    }

    /// Prepare for text of this size, with the prefix of each line.
    pub(crate) fn reserve(&mut self, size: usize) {
        self.headers.text.reserve_exact(size);
    }

    /// Forget the start line and collect fields.
    #[cfg_attr(verus_only, verus_spec(requires old(self).wf(false), ensures final(self).wf(true), final(self).content().len() == 12, final(self).base() == 12, final(self).count() == 0,
        final(self).partial() == Seq::<u8>::empty(), final(self).entries().len() == 0))]
    pub(crate) fn begin(&mut self) {
        self.headers.text.clear();
        self.open();
    }

    #[cfg_attr(verus_only, verus_spec(ensures final(self).content().len() == old(self).content().len()+12, final(self).line == final(self).content().len(), final(self).fields == old(self).fields, final(self).headers.end == old(self).headers.end))]
    fn open(&mut self) {
        self.headers.text.extend_from_slice(&[0; PREFIX]);
        self.line = self.headers.text.len();
    }

    /// Turn the current line into a field and begin the next one.
    #[cfg_attr(verus_only, verus_spec(out => requires old(self).wf(true), ensures final(self).wf(true), old(self).committed(*final(self),limit,out),
        out.is_ok() ==> final(self).count() == old(self).count() + 1 && final(self).count() <= limit && final(self).base() == final(self).content().len() && final(self).base() <= old(self).content().len()+12))]
    pub(crate) fn commit_field(&mut self, limit: usize) -> Result<&[u8], crate::parse::ParseError> {
        let name = crate::collect::commit_field(
            &mut self.headers.text,
            &mut self.headers.end,
            &mut self.fields,
            limit,
        )?;
        self.line = self.headers.end + PREFIX;
        Ok(name)
    }

    /// Drop the unused end of the buffer after the last field.
    #[cfg_attr(verus_only, verus_spec(requires old(self).wf(true), ensures final(self).packed(), final(self).content() == old(self).records(), final(self).records() == old(self).records(), valid(final(self).records()), final(self).count() == old(self).count(), final(self).content().len() <= old(self).content().len()))]
    pub(crate) fn finish(&mut self) {
        self.headers.text.truncate(self.headers.end);
        self.line = self.headers.end;
        #[cfg(verus_only)]
        proof! {
            assert(self.headers.end == self.headers.text.len());
            assert(self.records() =~= old(self).records());
            assert(self.headers.wf());
        }
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures self.packed() ==> out.wf(), out.raw_bytes() == self.records()))]
    pub(crate) fn headers(&self) -> &Headers {
        &self.headers
    }

    /// Finish and hand over, ready for another head.
    #[cfg_attr(verus_only, verus_spec(h =>
        requires old(self).wf(true), empty.empty(),
        ensures h.wf(), h.raw_bytes()==old(self).records(), final(self).empty(),
    ))]
    pub(crate) fn take(&mut self, mut empty: Self) -> Headers {
        self.finish();
        core::mem::swap(self, &mut empty);
        empty.headers
    }
}
