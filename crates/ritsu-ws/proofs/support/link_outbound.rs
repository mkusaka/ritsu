//! scripts/ws-links.py puts the session's frame bookkeeping here, over the real
//! frame queue, chunk, shutdown, waits and decoder. Payloads, keys, I/O errors
//! and the clock are models.
#![allow(unused_imports, unused_mut, unused_variables, unused_assignments, dead_code)]
#![feature(allocator_ext, proc_macro_hygiene)]
#[path = "crates/verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "crates/ritsu-ws/proofs/support/text.rs"]
mod text;
#[path = "crates/ritsu-ws/src/utf8.rs"]
mod utf8;
#[path = "crates/ritsu-ws/src/message.rs"]
mod message;
use message::{CloseCode, CloseFrame, Message};
#[path = "crates/ritsu-ws/proofs/support/ws_header.rs"]
mod wire_lemma;
#[path = "crates/ritsu-ws/proofs/support/ws_stream.rs"]
mod stream;
#[path = "crates/ritsu-ws/src/frame.rs"]
mod frame;
use frame::{rules, Decoder, Event, Opcode, ProtocolError, Role};
type ErrorKind = u32;
type IoError = ErrorKind;
type HandshakeError = ();
type HeadError = ();
type Rejection = ();
#[path = "crates/ritsu-ws/src/public_error.rs"]
mod public_error;
use public_error::Error;
type Instant = u128;
type Duration = u128;
#[path = "crates/ritsu-ws/src/shutdown.rs"]
mod shutdown;
use shutdown::{Outcome, Shutdown, Stop};
use std::task::Poll;
#[path = "crates/ritsu-ws/src/waits.rs"]
mod waits;
#[path = "crates/ritsu-ws/src/chunk.rs"]
mod chunk;
#[path = "crates/ritsu-ws/src/outgoing.rs"]
mod outgoing;
use outgoing::{data, Frames};
use vstd::prelude::*;
fn main() {}

verus! {
type Chunk = chunk::Chunk<Instant>;
const LEAVE: Duration = 100;
const WRITE_ZERO: ErrorKind = 1;
const INVALID_DATA: ErrorKind = 2;

#[verifier::external_body]
fn clock() -> Instant { unimplemented!() }

enum Payload { Text(Vec<u8>), Binary(Vec<u8>) }
impl Payload {
    spec fn opcode(&self) -> Opcode { if self is Text { Opcode::Text } else { Opcode::Binary } }
    spec fn bytes(&self) -> Seq<u8> { match self { Payload::Text(b) => b@, Payload::Binary(b) => b@ } }
    fn as_bytes(&self) -> (r: &[u8])
        ensures r@ == self.bytes(),
    {
        match self { Payload::Text(b) => b.as_slice(), Payload::Binary(b) => b.as_slice() }
    }
}

// Fresh masking keys, drawn from the system.
struct Keys(Vec<[u8; 4]>);
impl Keys {
    #[verifier::external_body]
    fn reserve(&mut self, count: usize) -> (r: Result<(), Error>)
        ensures r is Ok ==> final(self).0@.len() >= count, r is Err ==> *final(self) == *old(self),
    { unimplemented!() }
}

enum Sent { Bytes(usize), Flushed }

// One poll of the stream. Pending accepts no bytes of this offer, and only
// a completed flush can discharge the flush debt.
struct Writer {
    write: Poll<Result<usize, ErrorKind>>,
    flush: Poll<Result<(), ErrorKind>>,
    offered: Ghost<Seq<u8>>,
}
impl Writer {
    fn write(&mut self, rest: &[u8]) -> (r: Poll<Result<Sent, ErrorKind>>)
        ensures final(self).offered@ == rest@,
            r == match old(self).write { Poll::Pending => Poll::Pending,
                Poll::Ready(Ok(n)) => Poll::Ready(Ok(Sent::Bytes(n))),
                Poll::Ready(Err(e)) => Poll::Ready(Err(e)) },
    {
        proof { self.offered = Ghost(rest@); }
        match self.write {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(n)) => Poll::Ready(Ok(Sent::Bytes(n))),
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
        }
    }
    fn flush(&mut self) -> (r: Poll<Result<Sent, ErrorKind>>)
        ensures final(self).offered@ == Seq::<u8>::empty(),
            r == match old(self).flush { Poll::Pending => Poll::Pending,
                Poll::Ready(Ok(())) => Poll::Ready(Ok(Sent::Flushed)),
                Poll::Ready(Err(e)) => Poll::Ready(Err(e)) },
    {
        proof { self.offered = Ghost(Seq::empty()); }
        match self.flush {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(())) => Poll::Ready(Ok(Sent::Flushed)),
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
        }
    }
}

impl Chunk {
    fn poll_io(&self, writer: &mut Writer) -> (r: Poll<Result<Sent, ErrorKind>>)
        requires self.sent <= self.bytes@.len(),
        ensures final(writer).offered@ == self.rest(),
            self.rest().len() == 0 ==> match old(writer).flush {
                Poll::Pending => r is Pending, Poll::Ready(Ok(())) => r == Poll::Ready(Ok(Sent::Flushed)),
                Poll::Ready(Err(e)) => r == Poll::Ready(Err(e)),
            },
            self.rest().len() > 0 ==> match old(writer).write {
                Poll::Pending => r is Pending, Poll::Ready(Ok(n)) => r == Poll::Ready(Ok(Sent::Bytes(n))),
                Poll::Ready(Err(e)) => r == Poll::Ready(Err(e)),
            },
    {
        let result = match self.remaining() {
            /* POLL_IO */
        };
        assert(writer.offered@ =~= self.rest());
        result
    }
}

fn poll_cut(out: &mut Outbound, chunk: &mut Chunk, writer: &mut Writer)
    -> (r: Poll<Result<(), Error>>)
    requires old(out).wf(old(chunk)),
    ensures final(out).wf(final(chunk)), final(writer).offered@ == old(chunk).rest(),
        r is Pending ==> *final(chunk) == *old(chunk) && *final(out) == *old(out),
        old(chunk).rest().len() > 0 && old(writer).write is Pending ==> r is Pending,
        old(chunk).rest().len() > 0 ==> match old(writer).write {
            Poll::Ready(Ok(n)) if 0 < n <= old(chunk).rest().len() => (r matches Poll::Ready(Ok(_)))
                && final(chunk).rest() == old(chunk).rest().skip(n as int),
            _ => true,
        },
        old(chunk).rest().len() == 0 && old(writer).flush is Pending ==> r is Pending,
        old(chunk).rest().len() == 0 && (old(writer).flush matches Poll::Ready(Ok(_))) ==>
            (r matches Poll::Ready(Ok(_))) && final(chunk).done() && final(out).delivered == old(chunk).messages,
{
    let io = chunk.poll_io(writer);
    let ghost before = *chunk;
    match io {
        Poll::Pending => Poll::Pending,
        Poll::Ready(result) => {
            let result = Some(result);
            let ghost receipt = result;
            let committed = { /* COMMIT */ };
            proof {
                match receipt {
                    Some(Ok(Sent::Bytes(n))) if 0 < n <= before.rest().len() => {
                        assert(chunk.rest() == before.rest().skip(n as int) && committed is Ok);
                    },
                    Some(Ok(Sent::Flushed)) => {
                        assert(chunk.done() && out.delivered == before.messages && committed is Ok);
                    },
                    _ => {},
                }
            }
            Poll::Ready(committed)
        },
    }
}

// A kept buffer of an unusually large message is given back.
#[verifier::external_body]
fn large(bytes: &Vec<u8>, limit: usize) -> bool { unimplemented!() }

spec fn next(n: u64) -> u64 { if n == u64::MAX { 0 } else { (n + 1) as u64 } }

struct Outbound {
    role: Role, frames: Frames, keys: Keys, fragment_size: usize, write_buffer: usize,
    send_timeout: Option<Duration>, close_timeout: Duration, in_flight: usize, close_sent: bool,
    closing: waits::Closing, accepted: u64, delivered: u64, written: u64, flushes: u64,
    peer_close: Option<CloseFrame>, shutdown: Shutdown,
}

impl Outbound {
    // The frames and the one chunk that is on its way to the stream.
    spec fn wf(&self, chunk: &Chunk) -> bool {
        &&& self.role == self.frames.encoder.side() && self.fragment_size > 0
        &&& chunk.sent <= chunk.bytes@.len()
        &&& self.shutdown.stop is None ==> self.frames.wf() && self.in_flight == chunk.rest().len()
        &&& self.frames.wf() || (self.shutdown.stop is Some && self.frames.closing)
        &&& self.shutdown.wf()
    }

    fn stopped(&self) -> (r: bool)
        ensures r == self.shutdown.stop is Some,
    {
        /* STOPPED */
    }

    fn usable(&self) -> (r: Result<(), Error>)
        ensures (r is Ok) == (self.shutdown.stop is None),
    {
        shutdown::usable(self.shutdown.stop, |k: ErrorKind| -> (e: IoError) ensures e == k { k })
    }

    fn has_room(&self) -> (r: Result<bool, Error>)
        requires self.in_flight + self.frames.queue@.len() <= usize::MAX,
        ensures r is Ok ==> self.shutdown.stop is None && !self.frames.closing && self.accepted < u64::MAX,
    {
        /* HAS_ROOM */
    }

    // A message is accepted whole, behind everything accepted before it, or not at all.
    fn queue(&mut self, payload: Payload, Ghost(chunk): Ghost<Chunk>) -> (r: Result<(), Error>)
        requires old(self).wf(&chunk), payload.bytes().len() <= usize::MAX - 14,
            // A server never stores a masking key.
            old(self).role == Role::Server ==> old(self).keys.0@.len() == 0,
            old(self).in_flight + old(self).frames.queue@.len() <= usize::MAX,
        ensures final(self).wf(&chunk),
            r is Err ==> final(self).frames == old(self).frames && final(self).accepted == old(self).accepted,
            r is Ok ==> {
                &&& old(self).shutdown.stop is None && !old(self).frames.closing
                &&& final(self).accepted == old(self).accepted + 1
                &&& exists|keys: Seq<[u8; 4]>| final(self).frames.queue@ == old(self).frames.queue@
                    + #[trigger] data(payload.bytes(), old(self).fragment_size as nat,
                        payload.opcode(), keys)
            },
    {
        /* QUEUE */
    }

    // Only right after has_room: production calls this from queue and from send.
    fn queue_checked(&mut self, payload: Payload, Ghost(chunk): Ghost<Chunk>) -> (r: Result<(), Error>)
        requires old(self).wf(&chunk), payload.bytes().len() <= usize::MAX - 14,
            old(self).role == Role::Server ==> old(self).keys.0@.len() == 0,
            old(self).shutdown.stop is None, !old(self).frames.closing, old(self).accepted < u64::MAX,
        ensures final(self).wf(&chunk),
            old(self).role == Role::Server ==> r is Ok,
            r is Err ==> final(self).frames == old(self).frames && final(self).accepted == old(self).accepted,
            r is Ok ==> {
                &&& final(self).accepted == old(self).accepted + 1
                &&& exists|keys: Seq<[u8; 4]>| final(self).frames.queue@ == old(self).frames.queue@
                    + #[trigger] data(payload.bytes(), old(self).fragment_size as nat,
                        payload.opcode(), keys)
            },
    {
        /* QUEUE_CHECKED */
    }

    // A flush polled once commits delivery only if it was done.
    fn first_flush(&mut self, chunk: &mut Chunk, done: bool) -> (r: bool)
        requires old(self).wf(old(chunk)), old(chunk).sent == old(chunk).bytes@.len(),
        ensures final(self).wf(final(chunk)), r == done,
            !done ==> *final(self) == *old(self) && *final(chunk) == *old(chunk),
            done ==> final(chunk).done() && final(self).delivered == old(chunk).messages
                && final(self).flushes == next(old(self).flushes)
                && final(self).shutdown == old(self).shutdown && final(self).frames == old(self).frames,
    {
        /* FIRST_FLUSH */
    }

    // Nothing is loaded over an unsent suffix or an unfinished flush.
    fn load(&mut self, chunk: &mut Chunk) -> (r: Result<bool, Error>)
        requires old(self).wf(old(chunk)), old(self).role == Role::Server ==> old(self).keys.0@.len() == 0,
        ensures final(self).wf(final(chunk)), final(self).accepted == old(self).accepted,
            final(self).delivered == old(self).delivered,
            old(self).shutdown.stop is Some ==> *final(chunk) == *old(chunk) && *final(self) == *old(self)
                && (r == Ok::<bool, Error>(false)) == (old(self).delivered == old(self).accepted)
                && (r != Ok::<bool, Error>(false) ==> r is Err),
            old(self).shutdown.stop is None && !old(chunk).done() ==> r == Ok::<bool, Error>(true)
                && *final(chunk) == *old(chunk) && *final(self) == *old(self),
            r is Err ==> *final(chunk) == *old(chunk),
            final(self).flushes == old(self).flushes,
            // A new chunk takes everything that is queued.
            old(self).shutdown.stop is None && old(chunk).done() && r == Ok::<bool, Error>(true)
                ==> old(self).frames.pending_spec() && !final(self).frames.pending_spec(),
            // A new chunk comes only out of something queued, and the rest stays.
            old(self).shutdown.stop is None && !old(chunk).done() ==> *final(self) == *old(self),
            final(self).role == old(self).role,
            old(self).role == Role::Server ==> final(self).keys.0@.len() == 0,
    {
        /* LOAD */
    }

    // A flush asks for no further chunk after two have been flushed.
    fn load_owed(&mut self, chunk: &mut Chunk, start: u64) -> (r: Result<bool, Error>)
        requires old(self).wf(old(chunk)), old(self).role == Role::Server ==> old(self).keys.0@.len() == 0,
        ensures final(self).wf(final(chunk)),
            (old(self).flushes - start) % 0x1_0000_0000_0000_0000 >= 2 ==> r == Ok::<bool, Error>(false)
                && *final(self) == *old(self) && *final(chunk) == *old(chunk),
            r == Ok::<bool, Error>(true) ==> (old(self).flushes - start) % 0x1_0000_0000_0000_0000 < 2,
            final(self).flushes == old(self).flushes, final(self).role == old(self).role,
            old(self).role == Role::Server ==> final(self).keys.0@.len() == 0,
            !old(chunk).done() && r == Ok::<bool, Error>(true) ==> *final(chunk) == *old(chunk),
    {
        /* LOAD_OWED */
    }

    // One completion: the cursor moves by what the stream took, never over a
    // suffix that it did not take.
    fn sent(&mut self, chunk: &mut Chunk, result: Option<Result<Sent, ErrorKind>>) -> (r: Result<(), Error>)
        requires old(self).wf(old(chunk)),
            result matches Some(Ok(Sent::Flushed)) ==> old(chunk).sent == old(chunk).bytes@.len(),
        ensures final(self).wf(final(chunk)), final(chunk).bytes@ == old(chunk).bytes@,
            final(self).role == old(self).role, final(self).keys == old(self).keys,
            match result {
                Some(Ok(Sent::Flushed)) => r is Ok && final(chunk).done() && final(self).delivered == old(chunk).messages
                    && final(self).shutdown == old(self).shutdown && final(self).flushes == next(old(self).flushes)
                    && final(self).frames == old(self).frames,
                Some(Ok(Sent::Bytes(n))) if 0 < n <= old(chunk).rest().len() => r is Ok && !final(chunk).done()
                    && final(self).flushes == old(self).flushes
                    && final(chunk).rest() == old(chunk).rest().skip(n as int)
                    && final(self).shutdown == old(self).shutdown && final(self).frames == old(self).frames,
                _ => r is Err && *final(chunk) == *old(chunk) && final(self).shutdown.stop is Some
                    && (old(self).shutdown.stop is Some ==> final(self).shutdown.stop == old(self).shutdown.stop),
            },
            result is Some && result->0 is Err ==> r is Err,
    {
        /* SENT */
    }

    // The first reason stays, and a stop abandons every unscheduled frame.
    fn halt(&mut self, stop: Stop)
        requires old(self).shutdown.wf(),
        ensures final(self).shutdown.wf(), final(self).shutdown.stop is Some,
            old(self).shutdown.stop is Some ==> *final(self) == *old(self),
            old(self).shutdown.stop is None ==> final(self).shutdown.stop == Some(stop)
                && !final(self).frames.pending_spec() && final(self).in_flight == 0,
            final(self).frames.encoder == old(self).frames.encoder, final(self).frames.closing == old(self).frames.closing,
            final(self).role == old(self).role, final(self).keys == old(self).keys,
            final(self).fragment_size == old(self).fragment_size, final(self).closing == old(self).closing,
            final(self).written == old(self).written, final(self).delivered == old(self).delivered,
            final(self).flushes == old(self).flushes,
            final(self).accepted == old(self).accepted, final(self).close_timeout == old(self).close_timeout,
            final(self).shutdown.ending == old(self).shutdown.ending,
    {
        /* HALT */
    }

    fn end(&mut self, outcome: Outcome)
        requires old(self).shutdown.wf(), old(self).shutdown.ending is None,
        ensures final(self).shutdown.wf(), final(self).shutdown.stop is Some,
            final(self).shutdown.ending == Some(outcome),
    {
        /* END */
    }

    fn arm_close(&mut self)
        ensures *final(self) == (Outbound { closing: final(self).closing, ..*old(self) }),
            old(self).closing.handshake() is Some ==> final(self).closing.handshake() == old(self).closing.handshake(),
            old(self).closing.handshake() is None ==> exists|t: Instant|
                final(self).closing.handshake() == #[trigger] waits::after(t, Some(old(self).close_timeout)),
    {
        /* ARM */
    }

    // The first close starts the limit of the handshake; a later one cannot move it.
    fn start_close(&mut self, frame: Option<CloseFrame>, Ghost(chunk): Ghost<Chunk>)
        requires old(self).wf(&chunk), outgoing::status(frame).len() <= 125,
        ensures final(self).wf(&chunk), final(self).frames.closing, final(self).frames.queue == old(self).frames.queue,
            old(self).frames.closing ==> *final(self) == *old(self),
            !old(self).frames.closing && old(self).closing.handshake() is None ==> exists|t: Instant|
                final(self).closing.handshake() == #[trigger] waits::after(t, Some(old(self).close_timeout)),
    {
        /* START_CLOSE */
    }

    // Every event but a data message, which the session hands on itself.
    fn apply_control(&mut self, event: Event, Ghost(chunk): Ghost<Chunk>)
        requires old(self).wf(&chunk), event.bounded(usize::MAX), !(event is Message),
        ensures final(self).wf(&chunk), final(self).frames.queue == old(self).frames.queue,
            final(self).shutdown.failure == old(self).shutdown.failure,
            final(self).flushes == old(self).flushes, final(self).role == old(self).role,
            final(self).keys == old(self).keys,
            final(self).shutdown.peer_closed == (old(self).shutdown.peer_closed || event is Close),
            final(self).frames.closing == (old(self).frames.closing || event is Close),
            event is Close && !old(self).frames.closing && old(self).closing.handshake() is None
                ==> final(self).closing.handshake() is Some || exists|t: Instant|
                    #[trigger] waits::after(t, Some(old(self).close_timeout)) is None,
    {
        /* APPLY */
    }
}

// A write or a flush of the chunk that returned. It may have any result, also an
// error or the passed limit; only a flush needs a chunk with nothing left to write.
#[verifier::external_body]
fn completion(chunk: &Chunk) -> (r: Option<Result<Sent, ErrorKind>>)
    ensures r matches Some(Ok(Sent::Flushed)) ==> chunk.sent == chunk.bytes@.len(),
{ unimplemented!() }

// A control frame that the receiver hands over: any ping, pong or close.
#[verifier::external_body]
fn heard() -> (r: Event)
    ensures r.bounded(usize::MAX), !(r is Message),
{ unimplemented!() }

// The flush loop of a split sender ends, also if the receiver queues more
// between the turns. `pin` holds the loop of split.rs to these three calls.
fn flush_owed(out: &mut Outbound, chunk: &mut Chunk) -> (r: Result<(), Error>)
    requires old(out).wf(old(chunk)), old(out).role == Role::Server ==> old(out).keys.0@.len() == 0,
{
    let start = out.flushes;
    loop
        invariant out.wf(chunk), out.role == Role::Server ==> out.keys.0@.len() == 0,
            (out.flushes - start) % 0x1_0000_0000_0000_0000 <= 2,
        decreases 2 - (out.flushes - start) % 0x1_0000_0000_0000_0000,
            if chunk.done() { 1int } else { 0int }, chunk.rest().len(),
    {
        if !out.load_owed(chunk, start)? {
            return Ok(());
        }
        let returned = completion(chunk);
        out.sent(chunk, returned)?;
        // The receiver runs in between and may queue an answer each time.
        out.apply_control(heard(), Ghost(*chunk));
    }
}

// The pump of an undivided socket asks without a bound: nothing is queued while
// it runs, because only its own task reads.
fn pump(out: &mut Outbound, chunk: &mut Chunk) -> (r: Result<(), Error>)
    requires old(out).wf(old(chunk)), old(out).role == Role::Server ==> old(out).keys.0@.len() == 0,
{
    loop
        invariant out.wf(chunk), out.role == Role::Server ==> out.keys.0@.len() == 0,
        decreases 2 * (if out.frames.pending_spec() { 1int } else { 0int })
            + (if chunk.done() { 0int } else { 1int }), chunk.rest().len(),
    {
        if !out.load(chunk)? {
            return Ok(());
        }
        let taken = completion(chunk);
        out.sent(chunk, taken)?;
    }
}

// Received bytes other than payload of data messages in one turn of the task.
const TURN: usize = 16 * 1024;

// The scheduler: a yield wakes the task and waits; a checkpoint spends budget.
struct Task { yields: Ghost<nat>, checkpoints: Ghost<nat> }
impl Task {
    #[verifier::external_body]
    fn yield_now(&mut self)
        ensures final(self).yields@ == old(self).yields@ + 1, final(self).checkpoints == old(self).checkpoints,
    { unimplemented!() }
    #[verifier::external_body]
    fn checkpoint(&mut self)
        ensures final(self).checkpoints@ == old(self).checkpoints@ + 1, final(self).yields == old(self).yields,
    { unimplemented!() }
}

struct Wakes { count: Ghost<nat> }
impl Wakes {
    #[verifier::external_body]
    fn wake(&mut self)
        ensures final(self).count@ == old(self).count@ + 1,
    { unimplemented!() }
}

fn take(flag: &mut bool) -> (r: bool)
    ensures r == *old(flag), !*final(flag),
{
    let r = *flag;
    *flag = false;
    r
}

// One poll of yield_now: it is pending once, and only after it woke its task.
fn poll_yield(first: &mut bool, cx: &mut Wakes) -> (r: Poll<()>)
    ensures !*final(first),
        *old(first) ==> r is Pending && final(cx).count@ == old(cx).count@ + 1,
        !*old(first) ==> r is Ready && final(cx).count == old(cx).count,
{
    /* YIELD */
}

// `&mut bytes[..end]`: the standard library's range index.
#[verifier::external_body]
fn prefix(bytes: &mut Vec<u8>, end: usize) -> (r: &mut [u8])
    requires end <= old(bytes)@.len(),
    ensures r@ == old(bytes)@.take(end as int), final(r)@.len() == end,
        final(bytes)@ == final(r)@ + old(bytes)@.skip(end as int),
{ unimplemented!() }

// Buffers of Rust are at most isize::MAX bytes long; only buffer lengths pass here.
#[verifier::external_body]
fn allocated(n: usize) -> (r: usize)
    ensures r == n, r <= isize::MAX,
{ unimplemented!() }

spec fn payload_len(message: Message) -> nat {
    match message { Message::Binary(b) => b@.len(), Message::Text(s) => vstd::utf8::encode_utf8(s@).len() }
}

#[verifier::external_body]
fn message_len(message: &Message) -> (r: usize)
    ensures r == payload_len(*message), r <= isize::MAX,
{ unimplemented!() }

// The receiving side: the decoder, unread input and the wait for a message.
struct Input { bytes: Vec<u8>, start: usize }
enum Step { Message(Message), Again, NeedInput }
struct Inbound { decoder: Decoder, input: Input, work: usize, begun: Option<Instant>, received: Instant, untimed: bool, ended: Option<Outcome> }

impl Inbound {
    spec fn wf(&self) -> bool {
        self.decoder.failed() is None ==> self.decoder.wf()
    }

    // Before each step: at the bound the task yields and a new turn begins, and
    // every step spends budget.
    fn checkpoint(&mut self, task: &mut Task)
        ensures final(self).work < TURN,
            *final(self) == (Inbound { work: final(self).work, ..*old(self) }),
            final(task).checkpoints@ == old(task).checkpoints@ + 1,
            old(self).work >= TURN ==> final(self).work == 0 && final(task).yields@ == old(task).yields@ + 1,
            old(self).work < TURN ==> final(self).work == old(self).work && final(task).yields == old(task).yields,
    {
        /* CHECKPOINT */
    }

    // One step offers the decoder at most a turn of input, moves on or leaves the
    // open phase, and charges what it took and did not turn into payload. The
    // limit of a message runs on across its fragments and the controls between them.
    fn step(&mut self, out: &mut Outbound, Ghost(chunk): Ghost<Chunk>) -> (r: Step)
        requires old(self).wf(), old(self).decoder.failed() is None, old(out).shutdown.failure is None,
            old(out).wf(&chunk), old(self).input.start <= old(self).input.bytes@.len() <= isize::MAX,
            // The checkpoint before every step.
            old(self).work < TURN,
        ensures
            // A decoder error latches the connection out of the open phase.
            final(self).wf(),
            final(self).decoder.failed() is None || final(out).shutdown.failure is Some,
            final(out).wf(&chunk),
            final(self).ended == old(self).ended, final(out).frames.queue == old(out).frames.queue,
            (r is NeedInput) == (old(self).input.start == old(self).input.bytes@.len()),
            r is NeedInput ==> *final(self) == *old(self) && *final(out) == *old(out),
            final(self).decoder.failed() is None && !(r is NeedInput) ==> (
                final(self).begun == if final(self).decoder.idle() { None::<Instant> }
                else if old(self).begun is Some { old(self).begun } else { Some(final(self).received) }),
            !old(self).untimed ==> final(self).received == old(self).received,
            final(self).decoder.failed() is None && !(r is NeedInput) && !final(self).decoder.idle()
                && old(self).begun is None ==> !final(self).untimed,
            old(self).input.start <= final(self).input.start <= old(self).input.start + TURN,
            !(r is NeedInput) && final(self).decoder.failed() is None ==> final(self).input.start > old(self).input.start,
            final(self).work >= old(self).work,
            final(self).decoder.failed() is None && !(r is NeedInput) ==> ({
                let payload = match r {
                    Step::Message(m) => payload_len(m) as int,
                    _ => final(self).decoder.held(),
                };
                final(self).work - old(self).work >= old(self).decoder.held()
                    + (final(self).input.start - old(self).input.start) - payload
            }),
    {
        /* STEP */
    }

    // A read is recorded only if its count is what was appended.
    fn received_read(&mut self, result: Result<usize, ErrorKind>, timed: bool)
        ensures final(self).input == old(self).input, final(self).decoder == old(self).decoder,
            final(self).begun == old(self).begun,
            match result {
                Ok(n) if n == 0 => final(self).ended == Some(Outcome::Eof),
                Ok(n) if n == old(self).input.bytes@.len() => final(self).ended == old(self).ended
                    && final(self).untimed == !timed && (!timed ==> final(self).received == old(self).received),
                Ok(n) => final(self).ended == Some(Outcome::Io(INVALID_DATA)),
                Err(e) => final(self).ended == Some(Outcome::Io(e)) && final(self).received == old(self).received,
            },
    {
        /* RECEIVED */
    }
}
}
