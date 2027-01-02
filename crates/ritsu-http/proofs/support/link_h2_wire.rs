//! scripts/http-links.py puts the HTTP/2 transport adapters here. The stream,
//! the codec output and the protocol table are models.
#![allow(unused_imports, unused_mut, unused_variables, unused_assignments, dead_code)]
#![feature(proc_macro_hygiene)]
#[path = "crates/ritsu-http/src/h2/ledger.rs"]
mod ledger;
use vstd::prelude::*;
fn main() {}

verus! {
const PAGE: usize = 16384;
const DATA_PREFIX: usize = 9 + 16 + 9;
#[derive(PartialEq, Eq, vstd::prelude::Structural)]
enum Error { Cancel, Full, NoError }
#[derive(Clone, Copy)]
enum Polled { Pending, Ready(Result<usize, ()>) }

spec fn joined(v: [&[u8]; 5]) -> Seq<u8> { v[0]@ + (v[1]@ + v[2]@) + (v[3]@ + v[4]@) }
struct Io { accepted: Ghost<Seq<u8>> }
impl Io {
    // A stream takes a prefix of what it is offered. A count beyond it is a broken stream.
    #[verifier::external_body]
    fn poll_write(&mut self, b: &[u8]) -> (r: Polled)
        ensures match r {
            Polled::Ready(Ok(n)) => n <= b@.len() ==> final(self).accepted@ == old(self).accepted@ + b@.take(n as int),
            Polled::Pending => final(self).accepted == old(self).accepted,
            _ => true,
        },
    { unimplemented!() }
    // The nonempty slices of v in order. scripts/http-links.py pins how they are gathered.
    #[verifier::external_body]
    fn poll_write_vectored(&mut self, v: [&[u8]; 5]) -> (r: (Polled, usize))
        ensures r.1 == joined(v).len(), match r.0 {
            Polled::Ready(Ok(n)) => n <= r.1 ==> final(self).accepted@ == old(self).accepted@ + joined(v).take(n as int),
            Polled::Pending => final(self).accepted == old(self).accepted,
            _ => true,
        },
    { unimplemented!() }
}
spec fn count(r: Result<Option<usize>, ()>) -> int { match r { Ok(Some(n)) => n as int, _ => 0 } }

// The contract that output::Transport states for the proof of the output.
fn transport_write(io: &mut Io, v: [&[u8]; 5]) -> (r: Result<Option<usize>, ()>)
    requires v[2]@.len() == 0 ==> v[1]@.len() == 0, v[4]@.len() == 0 ==> v[3]@.len() == 0,
    ensures r is Ok ==> 0 <= count(r) <= joined(v).len()
        && final(io).accepted@ == old(io).accepted@ + joined(v).take(count(r)),
{
    proof {
        assert(io.accepted@ + joined(v).take(0) =~= io.accepted@);
        if v[2]@.len() == 0 && v[4]@.len() == 0 {
            assert(joined(v) =~= v[0]@);
        }
    }
    /* WRITER */
}

struct Streams { reports: Ghost<Seq<(u32, bool)>>, settings: Ghost<nat> }
impl Streams {
    #[verifier::external_body]
    fn written(&mut self, n: u32, pending: bool)
        ensures final(self).reports@ == old(self).reports@.push((n, pending)), final(self).settings == old(self).settings,
    { unimplemented!() }
    #[verifier::external_body]
    fn settings_written(&mut self)
        ensures final(self).settings@ == old(self).settings@ + 1, final(self).reports == old(self).reports,
    { unimplemented!() }
}
struct Chain;
struct Wire {
    left: usize, terminal: bool, goaways: Ghost<nat>, initial: bool, dirty: bool, selected: u64, flushed: u64, controls: bool,
    // The last attempt.
    taken: Ghost<Result<Option<usize>, ()>>, covered: Ghost<bool>,
}
impl Wire {
    fn pending(&self) -> (r: usize) ensures r == self.left { self.left }
    // output::attempt, proved in proofs/h2_output.rs: a count removes that much.
    #[verifier::external_body]
    fn attempt(&mut self) -> (r: (Result<Option<usize>, ()>, Chain))
        ensures final(self).taken@ == r.0, count(r.0) <= old(self).left, final(self).left == old(self).left - count(r.0),
            final(self).initial == old(self).initial, final(self).dirty == old(self).dirty,
            final(self).selected == old(self).selected, final(self).flushed == old(self).flushed,
            final(self).controls == old(self).controls, final(self).terminal == old(self).terminal,
            final(self).goaways == old(self).goaways,
    { unimplemented!() }

    fn write(&mut self, streams: &mut Streams) -> (r: Result<Option<Chain>, Error>)
        requires old(self).left <= u32::MAX,
        ensures
            old(self).left == 0 ==> r == Ok::<Option<Chain>, Error>(None) && *final(streams) == *old(streams),
            old(self).left != 0 ==> {
                let t = final(self).taken@;
                let n = count(t) as u32;
                &&& (r is Err) == (t is Err || t == Ok::<Option<usize>, ()>(Some(0)))
                &&& r is Ok ==> (r->Ok_0 is Some) == (count(t) > 0)
                &&& count(t) > 0 ==> final(streams).reports@ == old(streams).reports@.push((0, true)).push((n, true))
                    && final(self).dirty
                &&& count(t) == 0 ==> final(streams).reports@ == old(streams).reports@.push((0, true))
                    && final(self).dirty == old(self).dirty && final(streams).settings == old(streams).settings
                &&& count(t) > 0 ==> final(streams).settings@ == old(streams).settings@
                    + if old(self).initial && final(self).left == 0 { 1nat } else { 0nat }
            },
    {
        /* WRITE */
    }

    // output::flush, proved in proofs/h2_output.rs.
    #[verifier::external_body]
    fn flush_transport(&mut self, pending: usize) -> (r: Result<bool, ()>)
        ensures final(self).covered@ == (r == Ok::<bool, ()>(true)),
            r == Ok::<bool, ()>(true) ==> final(self).flushed == old(self).selected - pending && !final(self).dirty,
            r != Ok::<bool, ()>(true) ==> final(self).flushed == old(self).flushed && final(self).dirty == old(self).dirty,
            final(self).left == old(self).left, final(self).controls == old(self).controls,
    { unimplemented!() }

    // A flush that did not finish reports nothing, and the write stays unfinished.
    fn flush(&mut self, streams: &mut Streams, more: bool) -> (r: Result<(), Error>)
        ensures
            final(self).left == old(self).left,
            !old(self).dirty || final(self).covered@ ==> r is Ok && final(streams).reports@
                == old(streams).reports@.push((0, old(self).left != 0 || more || old(self).controls)),
            old(self).dirty && !final(self).covered@ ==> *final(streams) == *old(streams)
                && final(self).flushed == old(self).flushed && final(self).dirty,
    {
        /* FLUSH */
    }
}

fn set_flag(flag: &mut bool) -> (r: bool)
    ensures r == *old(flag), *final(flag),
{
    let r = *flag;
    *flag = true;
    r
}

impl Wire {
    // GOAWAY never goes between the bytes of a committed frame.
    #[verifier::external_body]
    fn goaway(&mut self, last: u32, e: Error)
        requires old(self).left == 0,
        ensures final(self).goaways@ == old(self).goaways@ + 1, final(self).terminal == old(self).terminal,
    { unimplemented!() }

    #[verifier::external_body]
    fn poll_flush(&mut self)
        ensures *final(self) == *old(self),
    { unimplemented!() }

    // The end of a connection: one GOAWAY at most, none for a cancelled one.
    fn fail(&mut self, last: u32, e: Error)
        ensures final(self).terminal,
            old(self).terminal || e == Error::Cancel ==> final(self).goaways == old(self).goaways
                && final(self).left == old(self).left,
            final(self).goaways@ <= old(self).goaways@ + 1,
    {
        /* FAIL */
    }
}

// Input. `taken` is every byte that the stream has handed over.
struct Reader { taken: Ghost<Seq<u8>>, ended: Ghost<bool> }
struct Input {
    io: Reader, buf: Vec<u8>, incoming: Option<(u32, u8, usize, usize)>,
    next_header: bool, pos: usize, end: usize, heard: bool, partial: Option<u64>,
    // The payload of the DATA frame that is being collected, so far.
    frame: Ghost<Seq<u8>>,
}
struct Frame { stream: u32, flags: u8, len: usize, payload: Vec<u8> }
impl Input {
    spec fn wf(&self) -> bool {
        &&& DATA_PREFIX <= self.buf@.len() <= PAGE && self.end <= self.buf@.len() && self.pos <= self.buf@.len()
        &&& self.incoming is Some ==> {
            let (_, _, len, filled) = self.incoming->0;
            &&& filled < len <= PAGE && filled <= self.buf@.len() && self.frame@ == self.buf@.take(filled as int)
        }
    }
    // poll_read_some on buf[from..to].
    #[verifier::external_body]
    fn read_range(&mut self, from: usize, to: usize) -> (r: Polled)
        requires from < to <= old(self).buf@.len(),
        ensures final(self).buf@.len() == old(self).buf@.len(), final(self).incoming == old(self).incoming,
            final(self).pos == old(self).pos, final(self).end == old(self).end, final(self).frame == old(self).frame,
            final(self).next_header == old(self).next_header,
            final(self).io.ended@ == (old(self).io.ended@ || r == Polled::Ready(Ok(0)) || (r is Ready && r->Ready_0 is Err)),
            match r {
                Polled::Ready(Ok(n)) => n <= to - from && {
                    let new = final(self).buf@.subrange(from as int, from + n);
                    &&& final(self).io.taken@ == old(self).io.taken@ + new
                    &&& final(self).buf@.take(from as int) == old(self).buf@.take(from as int)
                },
                _ => final(self).io.taken == old(self).io.taken && final(self).buf == old(self).buf,
            },
    { unimplemented!() }
    // ledger::split_header on the slice that was just filled.
    fn split(&mut self, from: usize, to: usize, remaining: usize, header: &mut [u8]) -> (n: usize)
        requires from <= to <= old(self).buf@.len(), remaining < old(self).end <= to - from,
            old(self).end - remaining <= old(header)@.len(),
        ensures final(self).end == remaining, n + remaining == old(self).end, n <= final(header)@.len(),
            final(header)@.take(n as int) == old(self).buf@.subrange(from + remaining, from + old(self).end),
            old(self).buf@.subrange(from as int, from + old(self).end)
                == old(self).buf@.subrange(from as int, from + remaining) + final(header)@.take(n as int),
            final(self).buf == old(self).buf, final(self).io == old(self).io, final(self).incoming == old(self).incoming,
            final(self).pos == old(self).pos, final(self).frame == old(self).frame,
    {
        let dst = vstd::slice::slice_subrange(self.buf.as_slice(), from, to);
        let n = ledger::split_header(dst, &mut self.end, remaining, header);
        proof { assert(dst@.subrange(remaining as int, old(self).end as int)
            =~= old(self).buf@.subrange(from + remaining, from + old(self).end));
            assert(old(self).buf@.subrange(from as int, from + old(self).end)
                =~= old(self).buf@.subrange(from as int, from + remaining) + header@.take(n as int)); }
        n
    }

    // A read lands behind what the frame already holds. What follows the frame
    // leaves the page before the page can move to a mailbox.
    fn read_into(&mut self, header: &mut [u8]) -> (r: Result<usize, Error>)
        requires old(self).wf(), old(header)@.len() == 0 || old(header)@.len() == 9, !old(self).io.ended@,
            old(self).incoming is Some && old(self).pos == old(self).end ==> {
                let (_, flags, len, _) = old(self).incoming->0;
                let ahead = if flags & 1 == 0 && len < PAGE / 2 { old(header)@.len() } else { 0 };
                len + ahead <= old(self).buf@.len()
            },
        ensures
            // The end of the stream and a failed read are errors, not empty input.
            final(self).io.ended@ == (r is Err), final(self).frame == old(self).frame, final(self).incoming == old(self).incoming,
            final(self).buf@.len() == old(self).buf@.len(),
            old(self).pos != old(self).end ==> r == Ok::<usize, Error>(0) && final(self).io == old(self).io
                && final(self).buf == old(self).buf && final(self).end == old(self).end,
            old(self).pos == old(self).end && r is Ok ==> final(self).pos == 0 && final(self).end <= PAGE && {
                let ahead = r->Ok_0;
                let from = match old(self).incoming { Some(x) => x.3 as int, None => 0 };
                &&& final(self).buf@.take(from) == old(self).buf@.take(from)
                &&& final(self).io.taken@ == old(self).io.taken@
                    + (final(self).buf@.subrange(from, from + final(self).end) + final(header)@.take(ahead as int))
                &&& old(self).incoming is None ==> ahead == 0
                &&& old(self).incoming is Some ==> from + final(self).end <= (old(self).incoming->0).2
                    && (ahead > 0 ==> from + final(self).end == (old(self).incoming->0).2)
            },
    {
        proof {
            assert(forall|s: Seq<u8>| #[trigger] (s + Seq::<u8>::empty()) =~= s);
        }
        /* READ_INTO */
    }

    // The DATA frame that spans reads ends with exactly its own bytes.
    fn collect(&mut self) -> (r: Option<Frame>)
        requires old(self).wf(), old(self).incoming is Some, old(self).pos == 0,
            (old(self).incoming->0).3 + old(self).end <= (old(self).incoming->0).2 <= old(self).buf@.len(),
        ensures ({
            let (stream, flags, len, filled) = old(self).incoming->0;
            let held = old(self).frame@ + old(self).buf@.subrange(filled as int, filled + old(self).end);
            &&& final(self).pos == old(self).end && final(self).end == old(self).end
            &&& final(self).buf == old(self).buf && final(self).io == old(self).io
            &&& filled + old(self).end < len ==> r is None && final(self).wf()
                && final(self).incoming == Some((stream, flags, len, (filled + old(self).end) as usize))
                && final(self).frame@ == held
            &&& filled + old(self).end == len ==> r is Some && final(self).incoming is None
                && final(self).next_header == (flags & 1 == 0)
                && r->0.stream == stream && r->0.flags == flags && r->0.payload@ == held
                && r->0.payload@ == final(self).buf@.take(len as int)
        }),
    {
        proof {
            let (_, _, len, filled) = self.incoming->0;
            let end = (filled + self.end) as int;
            assert(self.frame@ + self.buf@.subrange(filled as int, end) =~= self.buf@.take(end));
            self.frame@ = self.buf@.take(end);
        }
        /* INCOMING */
        None
    }

    // A payload that starts behind its header moves to the start of the page.
    #[verifier::external_body]
    fn shift(&mut self, from: usize, to: usize)
        requires from <= to <= old(self).buf@.len(),
        ensures final(self).buf@.len() == old(self).buf@.len(),
            final(self).buf@.take(to - from) == old(self).buf@.subrange(from as int, to as int),
            final(self).incoming == old(self).incoming, final(self).pos == old(self).pos, final(self).end == old(self).end,
            final(self).io == old(self).io, final(self).frame == old(self).frame, final(self).next_header == old(self).next_header,
    { unimplemented!() }

    // Codec::data_header recognized the header at `pos`.
    fn begin(&mut self, stream: u32, flags: u8, len: usize)
        requires old(self).wf(), old(self).incoming is None, old(self).pos + 9 <= old(self).end,
            old(self).end - old(self).pos < len + 9, len <= PAGE,
        ensures final(self).wf(), final(self).pos == final(self).end, final(self).end == old(self).end,
            final(self).incoming == Some((stream, flags, len, (old(self).end - old(self).pos - 9) as usize)),
            final(self).frame@ == old(self).buf@.subrange(old(self).pos + 9, old(self).end as int),
            final(self).io == old(self).io,
    {
        let input = vstd::slice::slice_subrange(self.buf.as_slice(), self.pos, self.end);
        proof { self.frame@ = self.buf@.subrange(self.pos + 9, self.end as int); }
        /* BEGIN */
    }
}
}
