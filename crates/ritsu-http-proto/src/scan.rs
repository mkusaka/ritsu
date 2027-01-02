//! Incremental HTTP/1 head and trailer scanning.
#[cfg(verus_only)]
use super::framing::{advance, scan, Line as WireLine, Scan};
use super::{
    framing::{head_line, head_part, line_byte, HeadPart, LineStep},
    headers::Incoming,
    packed::head_size,
    parse::{Limits, ParseError},
    Headers,
};
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
use core::fmt;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Accumulates one CRLF-terminated line. Judging each byte as it arrives
/// makes the result independent of how the input was split.
#[derive(Default)]
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Line {
    pub bytes: Vec<u8>,
    pub(super) cr: bool,
}
/// The length only. A partial line can hold a credential.
impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Line({} bytes)", self.bytes.len())
    }
}
impl Line {
    /// Return true when the line is complete. The caller then takes it.
    #[cfg_attr(verus_only, verus_spec(out => requires old(self).bytes.len() <= limit,
        ensures final(self).bytes.len() <= limit, out == Ok(true) ==> !final(self).cr,
          ({ let next = advance(WireLine { bytes:old(self).bytes@, cr:old(self).cr, step:LineStep::More },byte,limit);
             &&& out == interpreted(next.step,too_long)
             &&& final(self).bytes@ == next.bytes && final(self).cr == next.cr }),
    ))]
    pub(super) fn push_byte(
        &mut self,
        byte: u8,
        limit: usize,
        too_long: ParseError,
    ) -> Result<bool, ParseError> {
        interpret(
            line_byte(&mut self.bytes, &mut self.cr, byte, limit),
            too_long,
        )
    }
}

/// True if the line is complete.
#[cfg_attr(verus_only, verus_spec(out => ensures out == interpreted(step, too_long)))]
fn interpret(step: LineStep, too_long: ParseError) -> Result<bool, ParseError> {
    match step {
        LineStep::Complete => Ok(true),
        LineStep::More => Ok(false),
        LineStep::BareCr => Err(ParseError::BareCr),
        LineStep::BareLf => Err(ParseError::BareLf),
        LineStep::TooLong => Err(too_long),
    }
}

/// As [Line::push_byte], for a header or trailer line.
#[cfg_attr(verus_only, verus_spec(out =>
    requires old(incoming).wf(true), old(incoming).base() <= old(incoming).content().len() <= old(incoming).base() + limit,
    ensures final(incoming).wf(true), final(incoming).count() == old(incoming).count(), final(incoming).base() == old(incoming).base(),
      old(incoming).content().len() <= final(incoming).content().len() <= old(incoming).content().len()+1,
      final(incoming).content().len() <= final(incoming).base()+limit,
      final(incoming).entries() == old(incoming).entries(),
      ({ let room = if old(incoming).base()+limit <= usize::MAX { limit } else { (usize::MAX-old(incoming).base()) as usize };
         let next = advance(WireLine { bytes:old(incoming).partial(), cr:*old(cr), step:LineStep::More },byte,room);
         &&& out == interpreted(next.step,ParseError::HeaderTooLong)
         &&& final(incoming).partial() == next.bytes && *final(cr) == next.cr }),
))]
pub(super) fn field_byte(
    incoming: &mut Incoming,
    cr: &mut bool,
    byte: u8,
    limit: usize,
) -> Result<bool, ParseError> {
    let (text, limit) = incoming.target(limit);
    let step = line_byte(text, cr, byte, limit);
    #[cfg(verus_only)]
    proof! {
        let s = old(incoming).content();
        let base = old(incoming).base() as int;
        assert(text@.take(s.len() as int) =~= s);
        assert(s.push(byte).skip(base) =~= s.skip(base).push(byte));
    }
    interpret(step, ParseError::HeaderTooLong)
}

/// Accept the collected header or trailer line and return its name.
#[cfg_attr(verus_only, verus_spec(out => requires old(incoming).wf(true), ensures final(incoming).wf(true), old(incoming).committed(*final(incoming),limit,out), out.is_ok() ==> final(incoming).count() <= limit && final(incoming).count() == old(incoming).count()+1 && final(incoming).content().len() == final(incoming).base() && final(incoming).base() <= old(incoming).content().len()+12))]
pub(super) fn push_header(incoming: &mut Incoming, limit: usize) -> Result<&[u8], ParseError> {
    incoming.commit_field(limit)
}

/// State shared by both message directions. T is the parsed start line.
#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Head<T> {
    pub(super) limits: Limits,
    /// The start line, then the fields.
    pub(super) incoming: Incoming,
    pub(super) cr: bool,
    pub(super) total: usize,
    pub(super) start: Option<T>,
    // A server tolerates one empty line, which some clients append to a body.
    pub(super) skip_blank: bool,
    pub(super) failure: Option<ParseError>,
}
/// Without the start line, whose target can hold a credential.
impl<T> fmt::Debug for Head<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Head")
            .field("incoming", &self.incoming)
            .field("total", &self.total)
            .field("started", &self.start.is_some())
            .field("failure", &self.failure)
            .finish_non_exhaustive()
    }
}
#[cfg(verus_only)]
verus! {
pub(super) open spec fn interpreted(step: LineStep, limit: ParseError) -> Result<bool,ParseError> {
    match step {
        LineStep::More => Ok(false), LineStep::Complete => Ok(true),
        LineStep::BareCr => Err(ParseError::BareCr), LineStep::BareLf => Err(ParseError::BareLf),
        LineStep::TooLong => Err(limit),
    }
}

// Observable state: the representation of earlier fields does not affect
// the next byte, except for the offset used by the saturating line limit.
pub(super) struct Cursor<T> {
    pub(super) total: int, pub(super) base: int, pub(super) start: Option<T>,
    pub(super) entries: Seq<(Seq<u8>,Seq<u8>)>, pub(super) line: WireLine,
}
pub(super) type Outcome<T> = Result<Cursor<T>,ParseError>;

pub(super) open spec fn width<T>(s: Cursor<T>, l: Limits) -> usize {
    let n = s.base + if s.start.is_some() { l.header_line } else { l.start_line };
    if n > usize::MAX { usize::MAX } else { n as usize }
}
spec fn project(line: WireLine, base: int) -> WireLine {
    WireLine { bytes: line.bytes.skip(base), ..line }
}
pub(super) open spec fn empty_line() -> WireLine {
    WireLine { bytes: Seq::empty(), cr: false, step: LineStep::More }
}
pub(super) open spec fn finish_line<T>(s: Cursor<T>, l: Limits, skip: bool, start: spec_fn(Seq<u8>)->Result<T,ParseError>) -> Outcome<T> {
    let b = s.line.bytes;
    let error = if s.start.is_some() { ParseError::HeaderTooLong } else { ParseError::StartLineTooLong };
    match interpreted(s.line.step,error) {
        Err(e) => Err(e), Ok(false) => Ok(s),
        Ok(true) => if s.start.is_some() {
            if b.len() == 0 { Ok(s) } else {
                match super::collect::decision(b,s.entries.len() as int,l.headers) {
                    Err(e) => Err(e), Ok(pair) => Ok(Cursor { entries:s.entries.push(pair),
                        base:s.base+super::collect::size(b), line:empty_line(), ..s }),
                }
            }
        } else if skip && b.len() == 0 && s.total == 2 { Ok(Cursor { line:empty_line(), ..s }) }
        else { match start(b) {
            Err(e) => Err(e), Ok(t) => Ok(Cursor { start:Some(t), base:12, entries:Seq::empty(), line:empty_line(), ..s }),
        } },
    }
}
#[verifier::opaque]
pub(super) open spec fn byte<T>(state: Outcome<T>, b: u8, l: Limits, skip: bool, start: spec_fn(Seq<u8>)->Result<T,ParseError>) -> Outcome<T> {
    if state.is_err() || state.unwrap().line.step == LineStep::Complete { state }
    else {
        let s = state.unwrap();
        if s.total >= l.head_bytes { Err(ParseError::HeadTooLarge) } else {
            let line = advance(s.line,b,(width(s,l)-s.base) as usize);
            finish_line(Cursor { line, total:s.total+1, ..s },l,skip,start)
        }
    }
}
#[verifier::opaque]
pub(super) open spec fn walk<T>(s: Outcome<T>, bytes:Seq<u8>, l:Limits, skip:bool, start:spec_fn(Seq<u8>)->Result<T,ParseError>) -> Outcome<T>
    decreases bytes.len(),
{
    if bytes.len() == 0 { s } else { byte(walk(s,bytes.drop_last(),l,skip,start),bytes.last(),l,skip,start) }
}
pub(super) proof fn split_head<T>(s:Outcome<T>, a:Seq<u8>, b:Seq<u8>, l:Limits, skip:bool, f:spec_fn(Seq<u8>)->Result<T,ParseError>)
    ensures walk(s,a+b,l,skip,f) == walk(walk(s,a,l,skip,f),b,l,skip,f),
        s.is_err() || s.unwrap().line.step == LineStep::Complete ==> walk(s,b,l,skip,f) == s,
    decreases b.len(),
{
    reveal(byte);
    reveal(walk);
    if b.len()==0 { assert(a+b =~= a); } else {
        split_head(s,a,b.drop_last(),l,skip,f);
        assert((a+b).drop_last() =~= a+b.drop_last());
        assert((a+b).last() == b.last());
    }
}

// A bulk scan consumes precisely the same prefix as repeated byte steps.
proof fn scanned<T>(s:Cursor<T>, full:Seq<u8>, bytes:Seq<u8>, l:Limits, skip:bool, f:spec_fn(Seq<u8>)->Result<T,ParseError>)
    requires 0 <= s.base <= full.len() <= width(s,l), s.line.bytes == full.skip(s.base), s.line.step == LineStep::More,
        s.total+bytes.len() <= l.head_bytes,
    ensures ({
        let r = scan(Scan { line:WireLine { bytes:full, ..s.line }, used:0 },bytes,width(s,l));
        &&& s.base <= r.line.bytes.len() <= width(s,l) && r.used <= bytes.len()
        &&& (r.line.step == LineStep::More ==> r.used == bytes.len())
        &&& (r.line.step == LineStep::Complete ==> !r.line.cr)
        &&& walk(Ok(s),bytes.take(r.used as int),l,skip,f) == finish_line(Cursor {
            line:project(r.line,s.base), total:s.total+r.used, ..s },l,skip,f)
    }),
    decreases bytes.len(),
{
    reveal(byte);
    reveal(walk);
    let init = Scan { line:WireLine { bytes:full, ..s.line }, used:0 };
    if bytes.len()==0 { assert(bytes.take(0) =~= bytes); }
    else {
        let left = bytes.drop_last();
        scanned(s,full,left,l,skip,f);
        let p = scan(init,left,width(s,l));
        if p.line.step != LineStep::More { assert(bytes.take(p.used as int) =~= left.take(p.used as int)); }
        else {
            let prev = Cursor { line:project(p.line,s.base), total:s.total+p.used, ..s };
            assert(left.take(p.used as int) =~= left);
            assert(walk(Ok(s),left,l,skip,f) == Ok(prev));
            let b = bytes.last();
            assert(p.line.bytes.push(b).skip(s.base) =~= p.line.bytes.skip(s.base).push(b));
            assert(advance(prev.line,b,(width(s,l)-s.base) as usize) == project(advance(p.line,b,width(s,l)),s.base));
            assert(bytes.take(p.used as int+1) =~= bytes);
        }
    }
}

proof fn exhausted<T>(prev:Cursor<T>, rest:Seq<u8>, l:Limits, skip:bool, f:spec_fn(Seq<u8>)->Result<T,ParseError>)
    requires prev.total == l.head_bytes, prev.line.step==LineStep::More, rest.len()>0,
    ensures walk(Ok(prev),rest,l,skip,f)==Err(ParseError::HeadTooLarge),
{
    reveal(walk);
    reveal(byte);
    assert(rest.take(1) + rest.skip(1) =~= rest);
    split_head(Ok(prev),rest.take(1),rest.skip(1),l,skip,f);
    assert(rest.take(1).drop_last().len() == 0);
    assert(walk(Ok(prev),rest.take(1).drop_last(),l,skip,f) == Ok(prev));
    assert(walk(Ok(prev),rest.take(1),l,skip,f) == Err(ParseError::HeadTooLarge));
    split_head::<T>(Err(ParseError::HeadTooLarge),Seq::empty(),rest.skip(1),l,skip,f);
}
#[verifier::prophetic]
spec fn implements<T,F:Fn(&[u8])->Result<T,ParseError>>(f:F, act:spec_fn(Seq<u8>)->Result<T,ParseError>) -> bool {
    forall|s:&[u8], r:Result<T,ParseError>| call_ensures(f,(s,),r) ==> act(s@) == r
}
#[verifier::prophetic]
pub(super) closed spec fn action<T,F:Fn(&[u8])->Result<T,ParseError>>(f:F) -> spec_fn(Seq<u8>)->Result<T,ParseError> {
    choose|act:spec_fn(Seq<u8>)->Result<T,ParseError>| implements(f,act)
}
impl<T> Head<T> {
    pub(super) closed spec fn cursor(&self, done:bool) -> Cursor<T> {
        Cursor { total:self.total as int, base:self.incoming.base() as int, start:self.start, entries:self.incoming.entries(),
            line:WireLine { bytes:self.incoming.partial(), cr:self.cr, step:if done { LineStep::Complete } else { LineStep::More } } }
    }
    pub(super) closed spec fn wf(&self) -> bool {
        let buf = self.incoming;
        &&& self.total <= self.limits.head_bytes && buf.count() <= self.limits.headers
        &&& buf.wf(self.start.is_some()) && buf.content().len() <= self.total + 12*(buf.count()+1)
        &&& buf.base() <= buf.content().len() <= usize::MAX
        &&& buf.content().len() <= buf.base() + if self.start.is_some() { self.limits.header_line } else { self.limits.start_line }
    }
}
}
#[cfg_attr(verus_only, verus_verify)]
impl<T> Head<T> {
    #[cfg_attr(verus_only, verus_spec(out => ensures out.wf(), out.failure.is_none(), out.total == 0,
        out.limits == limits, out.skip_blank == skip_blank, out.start.is_none(), !out.cr, out.incoming.empty(),
    ))]
    pub(super) fn new(limits: Limits, skip_blank: bool) -> Self {
        Self {
            limits,
            incoming: Incoming::new(),
            cr: false,
            total: 0,
            start: None,
            skip_blank,
            failure: None,
        }
    }
}
impl<T> Head<T> {
    pub(super) fn is_partial(&self) -> bool {
        self.cr || self.start.is_some() || !self.incoming.is_empty()
    }

    // Keep the completed head in the caller rather than returning a second large Result.
    #[inline]
    pub(super) fn parse(
        &mut self,
        input: &[u8],
        start: impl Fn(&[u8]) -> Result<T, ParseError>,
    ) -> Result<(usize, Option<(T, Headers)>), ParseError> {
        if let Some(size) = self.reservation(input) {
            self.incoming.reserve(size);
        }
        let (used, done) = self.feed(input, start)?;
        if done {
            return Ok((used, self.finish(Incoming::new())));
        }
        Ok((used, None))
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.failure.is_some() || self.wf(),
        ensures out.is_some() == (self.failure.is_none() && input.len()>0 && self.incoming.content().len()==0),
            out.is_some() ==> out.unwrap() <= self.limits.head_bytes-self.total+12*(self.limits.headers+1) && out.unwrap() <= isize::MAX,
    ))]
    #[inline]
    fn reservation(&self, input: &[u8]) -> Option<usize> {
        if self.failure.is_none() && !input.is_empty() && self.incoming.is_empty() {
            Some(head_size(
                input,
                self.limits.headers,
                self.total,
                self.limits.head_bytes,
            ))
        } else {
            None
        }
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).wf(), old(self).failure.is_none(), old(self).start.is_some(), !old(self).cr, empty.empty(),
        ensures final(self).wf(), final(self).failure.is_none(), final(self).total==0, !final(self).cr,
            final(self).incoming.empty(), final(self).start.is_none(), final(self).limits==old(self).limits,
            out.is_some(), out.unwrap().1.wf(), out.unwrap().0 == old(self).start.unwrap(),
            out.unwrap().1.raw_bytes() == old(self).incoming.records(),
    ))]
    #[inline]
    pub(super) fn finish(&mut self, empty: Incoming) -> Option<(T, Headers)> {
        self.total = 0;
        let headers = self.incoming.take(empty);
        Some((self.start.take()?, headers))
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).failure.is_some() || old(self).wf(), forall|s:&[u8]| call_requires(start, (s,)),
            forall|s:&[u8], r:Result<T,ParseError>| call_ensures(start,(s,),r) ==> action(start)(s@) == r,
        ensures old(self).failure.is_some() ==> out == Err(old(self).failure.unwrap()),
            old(self).failure.is_none() ==> final(self).wf() && final(self).total <= old(self).limits.head_bytes,
            final(self).limits == old(self).limits, final(self).skip_blank == old(self).skip_blank,
            old(self).failure.is_none() ==> walk(Ok(old(self).cursor(false)),input@,old(self).limits,old(self).skip_blank,action(start)) ==
                match out { Err(e) => Err(e), Ok((_,done)) => Ok(final(self).cursor(done)) },
            match out { Err(e) => final(self).failure == Some(e),
              Ok((n, done)) => final(self).failure.is_none() && final(self).wf() && n <= input.len()
                && (done == (final(self).cursor(done).line.step == LineStep::Complete))
                && final(self).cursor(done).start == final(self).start
                && (done ==> final(self).start.is_some() && !final(self).cr)
                && final(self).incoming.packed() && final(self).incoming.entries() == final(self).cursor(done).entries
                && final(self).cursor(done).total == old(self).cursor(false).total + n && (!done ==> n == input.len()) },
    ))]
    pub(super) fn feed(
        &mut self,
        input: &[u8],
        start: impl Fn(&[u8]) -> Result<T, ParseError>,
    ) -> Result<(usize, bool), ParseError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        let result = self.read_head(input, start);
        if let Err(error) = result {
            self.failure = Some(error);
        }
        result
    }

    #[cfg_attr(verus_only, verus_verify(spinoff_prover))]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).wf(), forall|s:&[u8]| call_requires(start, (s,)),
            forall|s:&[u8], r:Result<T,ParseError>| call_ensures(start,(s,),r) ==> action(start)(s@) == r,
        ensures final(self).total <= old(self).limits.head_bytes, final(self).failure == old(self).failure,
            final(self).limits == old(self).limits, final(self).skip_blank == old(self).skip_blank, final(self).wf(),
            walk(Ok(old(self).cursor(false)),input@,old(self).limits,old(self).skip_blank,action(start)) ==
                match out { Err(e) => Err(e), Ok((_,done)) => Ok(final(self).cursor(done)) },
            match out { Ok((used, done)) => used <= input.len() && final(self).wf()
                && final(self).total == old(self).total + used && (done ==> final(self).start.is_some() && !final(self).cr) && (!done ==> used == input.len()),
                Err(_) => true },
    ))]
    fn read_head(
        &mut self,
        input: &[u8],
        start: impl Fn(&[u8]) -> Result<T, ParseError>,
    ) -> Result<(usize, bool), ParseError> {
        let mut used = 0;
        #[cfg(verus_only)]
        proof_decl! {
            let ghost f = action(start);
            let ghost answer = walk(Ok(self.cursor(false)),input@,self.limits,self.skip_blank,f);
        }
        #[cfg(verus_only)]
        proof! { assert(input@.skip(0) =~= input@); }
        #[cfg_attr(verus_only, verus_spec(
            invariant self.wf(), self.limits == old(self).limits, self.failure == old(self).failure,
                self.skip_blank == old(self).skip_blank,
                used <= input.len(), self.total == old(self).total + used,
                f == action(start), answer == walk(Ok(old(self).cursor(false)),input@,old(self).limits,old(self).skip_blank,f),
                answer == walk(Ok(self.cursor(false)),input@.skip(used as int),self.limits,self.skip_blank,f),
                forall|s:&[u8]| call_requires(start, (s,)),
                forall|s:&[u8], r:Result<T,ParseError>| call_ensures(start,(s,),r) ==> f(s@) == r,
            decreases input.len() - used,
        ))]
        while used < input.len() {
            let (limit, error) = match self.start {
                None => (self.limits.start_line, ParseError::StartLineTooLong),
                Some(_) => (self.limits.header_line, ParseError::HeaderTooLong),
            };
            // The scanner counts from the start of the buffer.
            #[cfg(verus_only)]
            proof! { assert(self.incoming.content().len() <= self.incoming.base() + limit); }
            #[cfg(verus_only)]
            proof_decl! {
                let ghost prev = self.cursor(false);
                let ghost full = self.incoming.content();
                let ghost rest = input@.skip(used as int);
                let ghost l = self.limits;
                let ghost skip = self.skip_blank;
            }
            #[cfg(verus_only)]
            proof! {
                if self.total == l.head_bytes {
                    exhausted(prev,rest,l,skip,f);
                }
            }
            let (text, limit) = self.incoming.target(limit);
            let (n, step) = head_line(
                text,
                &mut self.cr,
                &input[used..],
                limit,
                &mut self.total,
                self.limits.head_bytes,
            )
            .ok_or(ParseError::HeadTooLarge)?;
            used += n;
            #[cfg(verus_only)]
            proof! {
                let current = Cursor { line:WireLine { step, ..self.cursor(false).line }, ..self.cursor(false) };
                let suffix = input@.skip(used as int);
                let cap = l.head_bytes-prev.total;
                let b = rest.take(if rest.len() < cap { rest.len() as int } else { cap });
                assert(limit == width(prev,l));
                scanned(prev,full,b,l,skip,f);
                assert(step == LineStep::Complete ==> !self.cr);
                assert(current.total == prev.total + n);
                assert(answer == walk(finish_line(current,l,skip,f),suffix,l,skip,f)) by {
                    assert(b.take(n as int) =~= rest.take(n as int));
                    assert(rest.take(n as int)+suffix =~= rest);
                    split_head(Ok(prev),rest.take(n as int),suffix,l,skip,f);
                    assert(walk(Ok(prev),rest.take(n as int),l,skip,f) == finish_line(current,l,skip,f));
                }
                split_head(finish_line(current,l,skip,f),Seq::empty(),suffix,l,skip,f);
                assert(self.total == old(self).total + used && used <= input.len());
            }
            if !interpret(step, error)? {
                continue;
            }
            let line = self.incoming.line();
            match head_part(
                self.start.is_some(),
                line.is_empty(),
                self.skip_blank,
                self.total,
            ) {
                HeadPart::LeadingBlank => {
                    #[cfg(verus_only)]
                    proof! { assert(self.incoming.partial() =~= Seq::<u8>::empty()); }
                }
                HeadPart::Start => {
                    self.start = Some(start(line)?);
                    self.incoming.begin();
                    #[cfg(verus_only)]
                    proof! { assert(self.incoming.entries() =~= Seq::empty()); }
                }
                HeadPart::Field => {
                    push_header(&mut self.incoming, self.limits.headers)?;
                }
                HeadPart::End => {
                    return Ok((used, true));
                }
            }
        }
        #[cfg(verus_only)]
        proof! { reveal(walk); }
        Ok((used, false))
    }
}
