//! Incremental body decoding.
#[cfg(kani)]
#[path = "kani_chunk_magnitude.rs"]
mod kani_chunk_magnitude;
use super::{
    extensions::valid_extensions,
    framing::{
        chunk_data, chunk_delimiter, chunk_prefix, chunk_start, extension_total, take, Chunk,
    },
    headers::Incoming,
    outgoing::is_forbidden_trailer,
    scan::{field_byte, push_header, Line},
    Framing, Headers, Limits, ParseError,
};

#[cfg(verus_only)]
use super::{
    framing::{advance, bounded, invalid_suffix, magnitude, Line as WireLine, LineStep},
    scan::interpreted,
};
#[cfg(verus_only)]
use vstd::prelude::*;

/// One step of body decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify)]
pub enum BodyEvent<'a> {
    /// All input was consumed without completing anything.
    NeedInput,
    /// A nonempty piece of the body.
    Data(&'a [u8]),
    /// The body is complete. Unconsumed input belongs to the next message.
    End,
}

/// Decoder for the chunked transfer coding. The first error is permanent.
///
/// Whitespace around a chunk size is rejected, though RFC 9112 lets a
/// recipient accept it before an extension. Extensions are checked against
/// their grammar and otherwise ignored.
#[derive(Debug)]
#[cfg_attr(verus_only, verus_verify)]
pub struct ChunkedDecoder {
    limits: Limits,
    state: Chunk,
    line: Line,
    extensions: usize,
    trailer_bytes: usize,
    trailers: Incoming,
    trailer_cr: bool,
    failure: Option<ParseError>,
}

#[cfg(verus_only)]
verus! {
struct ChunkState {
    phase: Chunk, line: WireLine, extensions:int, trailer_bytes:int, base:int,
    entries: Seq<(Seq<u8>,Seq<u8>)>,
}
type Read = Result<(ChunkState,Seq<u8>,int),ParseError>;
spec fn blank() -> WireLine { WireLine { bytes:Seq::empty(), cr:false, step:LineStep::More } }
#[verifier::opaque]
spec fn metadata(s:ChunkState, b:u8, l:Limits) -> Result<ChunkState,ParseError> {
    match s.phase {
        Chunk::Size => {
            let line = advance(s.line,b,l.chunk_line);
            match interpreted(line.step,ParseError::ChunkExtensionTooLong) {
                Err(e) => Err(e), Ok(false) => Ok(ChunkState { line, ..s }),
                Ok(true) => match size_result(line.bytes) {
                    Err(e) => Err(e), Ok((n,k)) => {
                        if s.extensions+k > l.chunk_extension_bytes { Err(ParseError::ChunkExtensionTooLong) }
                        else { Ok(ChunkState { phase:if n==0 { Chunk::Trailers } else { Chunk::Data(n) },
                            extensions:s.extensions+k, base:if n==0 { 12 } else { 0 }, line:blank(), ..s }) }
                    }
                },
            }
        },
        Chunk::DataEnd(cr) => if !cr && b==13 { Ok(ChunkState { phase:Chunk::DataEnd(true), ..s }) }
            else if cr && b==10 { Ok(ChunkState { phase:Chunk::Size, ..s }) }
            else { Err(ParseError::InvalidChunkEnd) },
        Chunk::Trailers => {
            let room = if s.base+l.header_line <= usize::MAX { l.header_line } else { (usize::MAX-s.base) as usize };
            let line = advance(s.line,b,room);
            let t = ChunkState { line, trailer_bytes:s.trailer_bytes+1, ..s };
            if s.trailer_bytes >= l.trailer_bytes { Err(ParseError::TrailersTooLarge) }
            else { match interpreted(line.step,ParseError::HeaderTooLong) {
                Err(e) => Err(e), Ok(false) => Ok(t),
                Ok(true) => if line.bytes.len()==0 { Ok(ChunkState { phase:Chunk::Done, base:0, line:blank(), ..t }) }
                else { match super::collect::decision(line.bytes,s.entries.len() as int,l.headers) {
                    Err(e) => Err(e), Ok(pair) => if super::outgoing::forbidden(pair.0) { Err(ParseError::ForbiddenTrailer) }
                        else { Ok(ChunkState { entries:s.entries.push(pair), base:s.base+super::collect::size(line.bytes), line:blank(), ..t }) },
                } },
            } }
        },
        _ => Ok(s),
    }
}
spec fn consume(r: Read, b:u8, l:Limits) -> Read {
    match r {
        Err(_) => r, Ok((s,data,n)) => match s.phase {
            Chunk::Done => r,
            Chunk::Data(left) => Ok((ChunkState { phase:if left==1 { Chunk::DataEnd(false) } else { Chunk::Data((left-1) as u64) }, ..s },data.push(b),n+1)),
            _ => match metadata(s,b,l) { Err(e) => Err(e), Ok(t) => Ok((t,data,n+1)) },
        }
    }
}
#[verifier::opaque]
spec fn chunks(r:Read, input:Seq<u8>, l:Limits) -> Read
    decreases input.len(),
{
    if input.len()==0 { r } else { consume(chunks(r,input.drop_last(),l),input.last(),l) }
}
proof fn split_chunks(r:Read, a:Seq<u8>, b:Seq<u8>, l:Limits)
    ensures chunks(r,a+b,l) == chunks(chunks(r,a,l),b,l),
        r.is_err() || r.unwrap().0.phase == Chunk::Done ==> chunks(r,b,l) == r,
    decreases b.len(),
{
    reveal(chunks);
    if b.len()==0 { assert(a+b =~= a); } else {
        split_chunks(r,a,b.drop_last(),l);
        assert((a+b).drop_last() =~= a+b.drop_last());
        assert((a+b).last() == b.last());
    }
}
proof fn payload(s:ChunkState, n:int, data:Seq<u8>, l:Limits, left:u64)
    requires s.phase == Chunk::Data(left), 0 < left, data.len() <= left,
    ensures chunks(Ok((s,Seq::empty(),n)),data,l) == Ok((ChunkState {
        phase:if left==data.len() { Chunk::DataEnd(false) } else { Chunk::Data((left-data.len()) as u64) }, ..s }, data,n+data.len())),
    decreases data.len(),
{
    reveal(chunks);
    if data.len()==0 { assert(data =~= Seq::<u8>::empty()); } else {
        payload(s,n,data.drop_last(),l,left);
        assert(data.drop_last().push(data.last()) =~= data);
    }
}
proof fn next_byte(r:Read, input:Seq<u8>, i:int, l:Limits)
    requires 0 <= i < input.len(),
    ensures chunks(r,input.take(i+1),l) == consume(chunks(r,input.take(i),l),input[i],l),
{
    reveal(chunks);
    assert(input.take(i+1).drop_last() =~= input.take(i));
    assert(input.take(i+1).last()==input[i]);
}
// Data events may be cut by either the caller's quota or the end of a
// buffer. Carry the previous payload and wire debit through the next call.
spec fn carry(r:Read, prefix:Seq<u8>, used:int) -> Read {
    match r { Err(e) => Err(e), Ok((s,b,n)) => Ok((s,prefix+b,used+n)) }
}
proof fn resumed(r:Read, b:Seq<u8>, l:Limits, prefix:Seq<u8>, used:int)
    ensures chunks(carry(r,prefix,used),b,l) == carry(chunks(r,b,l),prefix,used),
    decreases b.len(),
{
    reveal(chunks);
    if b.len()>0 {
        resumed(r,b.drop_last(),l,prefix,used);
        let prev = chunks(r,b.drop_last(),l);
        if prev.is_ok() {
            let data = prev.unwrap().1;
            assert((prefix+data).push(b.last()) =~= prefix+data.push(b.last()));
        }
    }
}
impl BodyDecoder {
    pub proof fn empty_prefix(&self)
        ensures self.consumed(*self, Seq::empty(), 0),
    { reveal(chunks); }
    pub proof fn join_prefix(&self, middle: Self, after: Self, a: Seq<u8>, b: Seq<u8>, n: int, m: int)
        requires self.consumed(middle, a, n), middle.consumed(after, b, m),
        ensures self.consumed(after, a + b, n + m),
    {
        if let (Kind::Chunked(d), Kind::Chunked(e)) = (self.0, middle.0) {
            let init = Ok((d.cursor(), Seq::<u8>::empty(), 0int));
            let r = chunks(init, a, d.limits);
            let second = Ok((e.cursor(), Seq::<u8>::empty(), 0int));
            split_chunks(init, a, b, d.limits);
            assert(carry(second, r.unwrap().1, a.len() as int) == r);
            resumed(second, b, d.limits, r.unwrap().1, a.len() as int);
        }
    }
}
impl ChunkedDecoder {
    spec fn cursor(&self) -> ChunkState {
        let trailer = self.state == Chunk::Trailers;
        ChunkState { phase:self.state, extensions:self.extensions as int, trailer_bytes:self.trailer_bytes as int,
            base:if trailer { self.trailers.base() as int } else { 0 },
            entries:if trailer || self.done() { self.trailers.entries() } else { Seq::empty() },
            line:if trailer { WireLine { bytes:self.trailers.partial(), cr:self.trailer_cr, step:LineStep::More } }
                else { WireLine { bytes:self.line.bytes@, cr:self.line.cr, step:LineStep::More } } }
    }
    pub closed spec fn refines(&self, after:Self, b:Seq<u8>, out:Result<(usize,BodyEvent),ParseError>) -> bool {
        let init = Ok((self.cursor(),Seq::<u8>::empty(),0int));
        match out {
            Err(e) => chunks(init,b,self.limits)==Err(e),
            Ok((n,ev)) => {
                let data = match ev { BodyEvent::Data(v) => v@, _ => Seq::empty() };
                let result = Ok((after.cursor(),data,n as int));
                &&& chunks(init,b.take(n as int),self.limits) == result
                &&& ev == BodyEvent::End ==> chunks(init,b,self.limits) == result
            },
        }
    }
    pub closed spec fn initial(&self, limits: Limits) -> bool {
        self.limits == limits && self.state == Chunk::Size && self.failure.is_none()
            && self.extensions == 0 && self.trailer_bytes == 0 && self.trailers.empty()
            && self.line.bytes.len() == 0 && !self.line.cr
    }
    pub closed spec fn limits(&self) -> Limits { self.limits }
    pub closed spec fn failed(&self) -> Option<ParseError> { self.failure }
    pub closed spec fn done(&self) -> bool { self.state == Chunk::Done }
    pub closed spec fn payload_left(&self) -> u64 {
        if self.failure.is_some() { 0 } else { match self.state { Chunk::Data(n) => n, _ => 0 } }
    }
    pub closed spec fn wf(&self) -> bool {
        &&& self.line.bytes.len() <= self.limits.chunk_line
        &&& self.extensions <= self.limits.chunk_extension_bytes
        &&& self.trailer_bytes <= self.limits.trailer_bytes
        &&& self.trailers.count() <= self.limits.headers
        &&& self.trailers.content().len() <= self.trailer_bytes + 12 * (self.trailers.count()+1)
        &&& self.state == Chunk::Trailers ==> self.trailers.wf(true) && self.trailers.base() <= self.trailers.content().len() <= self.trailers.base()+self.limits.header_line
        &&& self.state != Chunk::Trailers && self.state != Chunk::Done ==> self.trailers.wf(false)
        &&& self.state != Chunk::Data(0)
        &&& self.state != Chunk::Size ==> self.line.bytes.len()==0 && !self.line.cr
        &&& self.state != Chunk::Trailers ==> !self.trailer_cr
    }
}
}
#[cfg_attr(verus_only, verus_verify)]
impl ChunkedDecoder {
    /// Create a decoder at the first chunk size line.
    #[cfg_attr(verus_only, verus_spec(out => ensures out.wf(), out.initial(limits), out.limits() == limits,
        out.failed().is_none(), !out.done(),
    ))]
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            state: Chunk::Size,
            line: Line {
                bytes: Vec::new(),
                cr: false,
            },
            extensions: 0,
            trailer_bytes: 0,
            trailers: Incoming::new(),
            trailer_cr: false,
            failure: None,
        }
    }
}
impl ChunkedDecoder {
    /// Return the number of consumed bytes and what they completed. A data
    /// event has at most max bytes, which must not be zero.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires max > 0, old(self).failed().is_some() || old(self).wf(),
        ensures old(self).failed().is_some() ==> out == Err(old(self).failed().unwrap()),
          old(self).failed().is_none() && old(self).done() ==> out == Ok((0, BodyEvent::End)),
          out.is_ok() ==> final(self).failed().is_none(),
          final(self).limits() == old(self).limits(),
          old(self).failed().is_none() ==> final(self).wf() && old(self).refines(*final(self),input@,out),
          0 < input.len() <= old(self).payload_left() && input.len() <= max
              ==> out.is_ok() && out.unwrap().0 == input.len() && match out.unwrap().1 {
                  BodyEvent::Data(d) => d@ == input@,
                  _ => false,
              },
          match out {
            Err(e) => final(self).failed() == Some(e),
            Ok((n,event)) => n <= input.len() && final(self).wf() && match event {
                BodyEvent::End => final(self).done(),
                BodyEvent::NeedInput => n == input.len() && !final(self).done(),
                BodyEvent::Data(d) => 0 < d.len() <= max && d.len() <= n && d@ == input@.subrange(n-d.len(), n as int),
            }
          },
    ))]
    pub fn decode<'a>(
        &mut self,
        input: &'a [u8],
        max: usize,
    ) -> Result<(usize, BodyEvent<'a>), ParseError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        let mut used = 0;
        #[cfg(verus_only)]
        proof_decl! { let ghost init = Ok((self.cursor(),Seq::<u8>::empty(),0int)); }
        #[cfg(verus_only)]
        proof! { assert(chunks(init,input@.take(0),self.limits) == init) by { reveal(chunks); }; }
        #[cfg_attr(verus_only, verus_spec(invariant self.wf(),
            init == Ok((old(self).cursor(),Seq::<u8>::empty(),0int)),
            chunks(init,input@.take(used as int),self.limits) == Ok((self.cursor(),Seq::<u8>::empty(),used as int)), self.failure.is_none(), used <= input.len(), self.limits == old(self).limits,
            self.trailer_bytes <= old(self).trailer_bytes + used, max > 0, old(self).failure.is_none(),
            old(self).done() ==> used == 0 && self.done(),
            old(self).payload_left() > 0 ==> used == 0 && self.state == old(self).state,
            decreases input.len() - used))]
        loop {
            if matches!(self.state, Chunk::Done) {
                #[cfg(verus_only)]
                proof! {
                    let a = input@.take(used as int);
                    let b = input@.skip(used as int);
                    assert(a+b =~= input@);
                    split_chunks(init,a,b,self.limits);
                    split_chunks(chunks(init,a,self.limits),Seq::empty(),b,self.limits);
                }
                return Ok((used, BodyEvent::End));
            }
            let rest = &input[used..];
            let Some(&byte) = rest.first() else {
                #[cfg(verus_only)]
                proof! {
                    assert(input@.take(used as int) =~= input@);
                    assert(!self.done());
                    assert(old(self).refines(*self,input@,Ok((used,BodyEvent::NeedInput))));
                }
                return Ok((used, BodyEvent::NeedInput));
            };
            if let Chunk::Data(left) = self.state {
                let (data, next) = chunk_data(rest, left, max);
                #[cfg(verus_only)]
                proof! {
                    payload(self.cursor(),used as int,data@,self.limits,left);
                    assert(input@.take(used as int)+data@ =~= input@.take(used+data.len()));
                    split_chunks(init,input@.take(used as int),data@,self.limits);
                }
                self.state = next;
                return Ok((used + data.len(), BodyEvent::Data(data)));
            }
            #[cfg(verus_only)]
            proof! { next_byte(init,input@,used as int,self.limits); }
            used += 1;
            if let Err(error) = self.step(byte) {
                #[cfg(verus_only)]
                proof! {
                    let a = input@.take(used as int);
                    let b = input@.skip(used as int);
                    assert(a+b =~= input@);
                    assert(chunks(init,a,self.limits) == Err(error));
                    split_chunks(init,a,b,self.limits);
                    split_chunks(Err(error),Seq::empty(),b,self.limits);
                }
                self.failure = Some(error);
                return Err(error);
            }
        }
    }

    /// True once the last chunk and its trailers have been consumed.
    #[cfg_attr(verus_only, verus_spec(out => ensures out == self.done()))]
    pub fn is_done(&self) -> bool {
        matches!(self.state, Chunk::Done)
    }

    /// Fields received after the last chunk. Complete once decoding ends.
    pub fn trailers(&self) -> &Headers {
        self.trailers.headers()
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).wf(), old(self).state != Chunk::Done, !(old(self).state is Data),
        ensures final(self).limits == old(self).limits, final(self).failure == old(self).failure,
          metadata(old(self).cursor(),byte,old(self).limits) == match out { Err(e) => Err(e), Ok(()) => Ok(final(self).cursor()) },
          final(self).wf(), out.is_ok() ==> final(self).trailer_bytes == old(self).trailer_bytes + (if old(self).state == Chunk::Trailers { 1int } else { 0int }),
    ))]
    fn step(&mut self, byte: u8) -> Result<(), ParseError> {
        #[cfg(verus_only)]
        proof! { reveal(metadata); }
        match self.state {
            Chunk::Size => {
                let limit = self.limits.chunk_line;
                let error = ParseError::ChunkExtensionTooLong;
                if self.line.push_byte(byte, limit, error)? {
                    let (size, extension) = chunk_size(&self.line.bytes)?;
                    self.extensions = extension_total(
                        self.extensions,
                        extension,
                        self.limits.chunk_extension_bytes,
                    )
                    .ok_or(error)?;
                    self.line.bytes.clear();
                    self.state = chunk_start(size);
                    if matches!(self.state, Chunk::Trailers) {
                        self.trailers.begin();
                    }
                }
            }
            Chunk::DataEnd(seen) => {
                self.state = chunk_delimiter(seen, byte).ok_or(ParseError::InvalidChunkEnd)?;
            }
            Chunk::Trailers => {
                if self.trailer_bytes >= self.limits.trailer_bytes {
                    return Err(ParseError::TrailersTooLarge);
                }
                self.trailer_bytes += 1;
                let limit = self.limits.header_line;
                if field_byte(&mut self.trailers, &mut self.trailer_cr, byte, limit)? {
                    if self.trailers.line().is_empty() {
                        self.trailers.finish();
                        self.state = Chunk::Done;
                        #[cfg(verus_only)]
                        proof! { assert(self.line.bytes@ =~= Seq::<u8>::empty()); }
                        return Ok(());
                    }
                    let name = push_header(&mut self.trailers, self.limits.headers)?;
                    if is_forbidden_trailer(name) {
                        return Err(ParseError::ForbiddenTrailer);
                    }
                }
            }
            Chunk::Data(_) | Chunk::Done => unreachable!("handled by decode"),
        }
        Ok(())
    }
}

#[cfg(verus_only)]
verus! {
spec fn valid_prefix(b: Seq<u8>, n:int) -> bool {
    &&& 0 < n <= b.len() && (n == b.len() || b[n] == 59)
    &&& forall|j:int| 0 <= j < n ==> #[trigger] b[j] != 59
    &&& bounded(magnitude(b.take(n),16)).is_some()
}
spec fn size_result(b: Seq<u8>) -> Result<(u64,usize),ParseError> {
    if exists|i:int| valid_prefix(b,i) {
        let n = choose|i:int| valid_prefix(b,i);
        if super::extensions::accepts(b.skip(n)) {
            Ok((bounded(magnitude(b.take(n),16)).unwrap(),(b.len()-n) as usize))
        } else { Err(ParseError::InvalidChunkExtension) }
    } else { Err(ParseError::InvalidChunkSize) }
}
proof fn prefix_end(b: Seq<u8>, n:int, number:Option<u64>)
    requires 0 <= n <= b.len(), forall|j:int| 0 <= j < n ==> #[trigger] b[j] != 59,
        number == (if n == 0 { None } else { bounded(magnitude(b.take(n),16)) }),
        n < b.len() && (n == 0 || number.is_some()) ==> b[n] == 59,
    ensures if number.is_none() { size_result(b) == Err(ParseError::InvalidChunkSize) }
        else { size_result(b) == if super::extensions::accepts(b.skip(n)) { Ok((number.unwrap(),(b.len()-n) as usize)) } else { Err(ParseError::InvalidChunkExtension) } },
{
    assert forall|i:int| valid_prefix(b,i) implies i == n by {
        if i < n { assert(b[i] != 59); }
        if i > n {
            assert(b[n] != 59);
            assert(b.take(i).take(n) =~= b.take(n));
            invalid_suffix(b.take(i),n as nat,16);
        }
    }
    if number.is_some() { assert(valid_prefix(b,n)); assert(exists|j:int| valid_prefix(b,j)); }
    if exists|j:int| valid_prefix(b,j) { let i = choose|j:int| valid_prefix(b,j); assert(i == n); }
}
}

/// Return the size and the length of the extension part.
#[cfg_attr(verus_only, verus_spec(out => ensures out == size_result(line@), match out {
    Ok((size, n)) => {
        let end = line.len() - n;
        &&& n < line.len() && super::extensions::accepts(line@.skip(end))
        &&& (n > 0 ==> line@[end] == 59)
        &&& forall|i:int| 0 <= i < end ==> #[trigger] line@[i] != 59
        &&& super::framing::bounded(super::framing::magnitude(line@.take(end),16)) == Some(size)
    }, Err(_) => true,
}))]
fn chunk_size(line: &[u8]) -> Result<(u64, usize), ParseError> {
    let (number, end) = chunk_prefix(line);
    #[cfg(verus_only)]
    proof! { prefix_end(line@,end as int,number); }
    let size = number.ok_or(ParseError::InvalidChunkSize)?;
    let extension = &line[end..];
    #[cfg(verus_only)]
    proof! { if extension.len() == 0 { super::extensions::empty(extension@); } }
    if !extension.is_empty() && !valid_extensions(extension) {
        return Err(ParseError::InvalidChunkExtension);
    }
    Ok((size, extension.len()))
}

#[derive(Debug)]
#[cfg_attr(verus_only, verus_verify)]
enum Kind {
    Length(u64),
    /// Much larger than the others and not needed for most messages.
    Chunked(Box<ChunkedDecoder>),
    UntilClose {
        ended: bool,
    },
}

/// Decoder for a body with any framing.
#[derive(Debug)]
#[cfg_attr(verus_only, verus_verify)]
pub struct BodyDecoder(Kind);

#[cfg(verus_only)]
verus! {
impl BodyDecoder {
    // A successful prefix accounts for exactly these wire and payload bytes.
    pub closed spec fn consumed(&self, after: Self, wire: Seq<u8>, payload: int) -> bool {
        &&& 0 <= payload <= wire.len()
        &&& match (self.0, after.0) {
            (Kind::Length(n), Kind::Length(m)) => payload == wire.len() && n == m + payload,
            (Kind::UntilClose { ended: a }, Kind::UntilClose { ended: b }) =>
                a == b && payload == wire.len() && (!a || payload == 0),
            (Kind::Chunked(d), Kind::Chunked(e)) => {
                let r = chunks(Ok((d.cursor(), Seq::empty(), 0int)), wire, d.limits);
                &&& d.limits == e.limits && d.failed() == e.failed()
                &&& r.is_ok() && r.unwrap().0 == e.cursor()
                &&& r.unwrap().1.len() == payload && r.unwrap().2 == wire.len()
            },
            _ => false,
        }
    }
    pub closed spec fn wf(&self) -> bool { match self.0 { Kind::Chunked(d) => d.failed().is_some() || d.wf(), _ => true } }
    pub closed spec fn chunked(&self) -> bool { self.0 is Chunked }
    pub closed spec fn initial_chunks(&self, limits: Limits) -> bool {
        match self.0 { Kind::Chunked(d) => d.initial(limits), _ => false }
    }
    pub closed spec fn done(&self) -> bool {
        match self.0 { Kind::Chunked(d) => d.done(), Kind::Length(n) => n == 0, Kind::UntilClose { ended } => ended }
    }
    pub closed spec fn eof_body(&self) -> bool { self.0 is UntilClose }
    pub closed spec fn left(&self) -> Option<u64> {
        match self.0 { Kind::Length(n) => Some(n), _ => None }
    }
    pub closed spec fn payload_left(&self) -> u64 {
        match self.0 { Kind::Length(n) => n, Kind::Chunked(d) => d.payload_left(), _ => 0 }
    }
    pub open spec fn available(&self) -> nat {
        if self.done() { 0 } else { match self.left() { Some(n) => n as nat, None => u64::MAX as nat } }
    }
    pub open spec fn plain(&self, after: Self, bytes: Seq<u8>, max: usize, out: Result<(usize, BodyEvent), ParseError>) -> bool {
        let k = super::framing::window(bytes.len(), self.available(), max as nat);
        &&& !after.chunked() && after.eof_body() == self.eof_body()
        &&& match self.left() {
            Some(left) => after.left() == Some((left-k) as u64) && after.done() == (left == k),
            None => after.left().is_none() && after.done() == self.done(),
        }
        &&& match out {
            Ok((n, BodyEvent::Data(s))) => n == k && s@ == bytes.take(k as int) && !self.done(),
            Ok((0, BodyEvent::NeedInput)) => k == 0 && !self.done(),
            Ok((0, BodyEvent::End)) => k == 0 && self.done(),
            _ => false,
        }
    }
}
}
#[cfg_attr(verus_only, verus_verify)]
impl BodyDecoder {
    /// Start decoding right after a message head.
    #[cfg_attr(verus_only, verus_spec(out => ensures out.wf(),
        out.done() == (framing == Framing::Length(0)),
        out.chunked() == (framing == Framing::Chunked),
        out.chunked() ==> out.initial_chunks(limits),
        out.eof_body() == (framing == Framing::UntilClose),
        out.left() == match framing { Framing::Length(n) => Some(n), _ => None },
    ))]
    pub fn new(framing: Framing, limits: Limits) -> Self {
        Self(match framing {
            Framing::Length(length) => Kind::Length(length),
            Framing::Chunked => Kind::Chunked(Box::new(ChunkedDecoder::new(limits))),
            Framing::UntilClose => Kind::UntilClose { ended: false },
        })
    }
}
impl BodyDecoder {
    /// Return the number of consumed bytes and what they completed. A data
    /// event has at most max bytes, which must not be zero.
    #[cfg_attr(verus_only, verus_spec(out =>
       requires max > 0, old(self).wf(),
       ensures final(self).wf(), !old(self).chunked() ==> old(self).plain(*final(self), input@, max, out),
         old(self).left() == Some(0) ==> *final(self) == *old(self) && out == Ok((0, BodyEvent::End)),
         0 < input.len() <= old(self).payload_left() && input.len() <= max
             ==> out.is_ok() && out.unwrap().0 == input.len() && match out.unwrap().1 {
                 BodyEvent::Data(d) => d@ == input@,
                 _ => false,
             },
         match out {
         Err(_) => old(self).chunked(),
         Ok((n, event)) => n <= input.len() && old(self).consumed(*final(self),input@.take(n as int),
            match event { BodyEvent::Data(d) => d.len() as int, _ => 0int }) && match event {
            BodyEvent::Data(d) => 0 < d.len() <= max && d.len() <= n && d@ == input@.subrange(n-d.len(),n as int),
            BodyEvent::End => final(self).done() && (old(self).chunked() || n == 0),
            BodyEvent::NeedInput => n == input.len() && !final(self).done(),
         }
       },
    ))]
    pub fn decode<'a>(
        &mut self,
        input: &'a [u8],
        max: usize,
    ) -> Result<(usize, BodyEvent<'a>), ParseError> {
        let mut unlimited = u64::MAX;
        let left = match &mut self.0 {
            Kind::Chunked(decoder) => return decoder.decode(input, max),
            Kind::Length(0) | Kind::UntilClose { ended: true } => return Ok((0, BodyEvent::End)),
            Kind::Length(left) => left,
            Kind::UntilClose { .. } => &mut unlimited,
        };
        let data = take(input, left, max);
        if data.is_empty() {
            return Ok((0, BodyEvent::NeedInput));
        }
        Ok((data.len(), BodyEvent::Data(data)))
    }

    /// Record the end of the stream. Returns false if it truncated the body.
    #[cfg_attr(verus_only, verus_spec(out => ensures out == final(self).done(), out == (old(self).done() || old(self).eof_body()), final(self).left() == old(self).left()))]
    pub fn end_input(&mut self) -> bool {
        if let Kind::UntilClose { ended } = &mut self.0 {
            *ended = true;
        }
        self.is_done()
    }

    /// True once nothing of this body remains on the stream.
    #[cfg_attr(verus_only, verus_spec(out => ensures out == self.done()))]
    pub fn is_done(&self) -> bool {
        match &self.0 {
            Kind::Length(left) => *left == 0,
            Kind::Chunked(decoder) => decoder.is_done(),
            Kind::UntilClose { ended } => *ended,
        }
    }

    /// Bytes left to receive, if the framing announces a length.
    #[cfg_attr(verus_only, verus_spec(out => ensures out == self.left()))]
    pub fn remaining(&self) -> Option<u64> {
        match &self.0 {
            Kind::Length(left) => Some(*left),
            _ => None,
        }
    }

    /// Consecutive payload bytes before any framing, or zero if unknown.
    #[cfg_attr(verus_only, verus_spec(n => ensures n == self.payload_left()))]
    pub fn contiguous_payload(&self) -> u64 {
        match &self.0 {
            Kind::Length(n) => *n,
            Kind::Chunked(d) if d.failure.is_none() => match d.state {
                Chunk::Data(n) => n,
                _ => 0,
            },
            _ => 0,
        }
    }

    /// Trailer fields of a complete chunked body.
    pub fn trailers(&self) -> Option<&Headers> {
        match &self.0 {
            Kind::Chunked(decoder) if decoder.is_done() => Some(decoder.trailers()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaped_extension_and_trailer_limits_count_every_byte_across_splits() {
        let extension = b";x=\"a\\\";b\"";
        let trailers = b"X: y\r\n\r\n";
        let wire = [b"0".as_slice(), extension, b"\r\n", trailers, b"next"].concat();
        let end = wire.len() - 4;
        for split in 0..=wire.len() {
            for error in [
                None,
                Some(ParseError::ChunkExtensionTooLong),
                Some(ParseError::TrailersTooLarge),
            ] {
                let limits = Limits {
                    chunk_extension_bytes: extension.len()
                        - usize::from(error == Some(ParseError::ChunkExtensionTooLong)),
                    trailer_bytes: trailers.len()
                        - usize::from(error == Some(ParseError::TrailersTooLarge)),
                    ..Limits::default()
                };
                let mut decoder = ChunkedDecoder::new(limits);
                let result = decoder.decode(&wire[..split], 1).and_then(|(n, event)| {
                    if event == BodyEvent::End {
                        return Ok((n, event));
                    }
                    assert_eq!((n, event), (split, BodyEvent::NeedInput));
                    decoder
                        .decode(&wire[n..], 1)
                        .map(|(m, event)| (n + m, event))
                });
                if let Some(e) = error {
                    assert_eq!(result, Err(e));
                    assert_eq!(decoder.decode(b"0\r\n\r\n", 1), Err(e));
                } else {
                    assert_eq!(result, Ok((end, BodyEvent::End)));
                    assert_eq!(decoder.trailers().get("x"), Some(b"y".as_slice()));
                    assert_eq!(decoder.decode(&wire[end..], 1), Ok((0, BodyEvent::End)));
                }
            }
        }
    }

    #[test]
    fn cumulative_extensions_cannot_wrap() {
        let mut decoder = ChunkedDecoder::new(Limits::default());
        decoder.limits.chunk_extension_bytes = usize::MAX;
        decoder.extensions = usize::MAX - 1;
        assert_eq!(
            decoder.decode(b"1;a\r\n", 1).unwrap_err(),
            ParseError::ChunkExtensionTooLong
        );
        assert_eq!(
            decoder.decode(b"x", 1).unwrap_err(),
            ParseError::ChunkExtensionTooLong
        );
    }
}
