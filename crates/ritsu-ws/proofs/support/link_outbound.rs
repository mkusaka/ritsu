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

// A kept buffer of an unusually large message is given back.
#[verifier::external_body]
fn large(bytes: &Vec<u8>, limit: usize) -> bool { unimplemented!() }

struct Outbound {
    role: Role, frames: Frames, keys: Keys, fragment_size: usize, write_buffer: usize,
    send_timeout: Option<Duration>, close_timeout: Duration, in_flight: usize, close_sent: bool,
    closing: waits::Closing, accepted: u64, delivered: u64, written: u64,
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

    fn reserve_keys(&mut self, count: usize) -> (r: Result<(), Error>)
        requires old(self).role == Role::Server ==> old(self).keys.0@.len() == 0,
        ensures *final(self) == (Outbound { keys: final(self).keys, ..*old(self) }),
            old(self).role == Role::Server ==> final(self).keys.0@.len() == 0 && r is Ok,
            r is Ok && old(self).role == Role::Client ==> final(self).keys.0@.len() >= count,
    {
        /* RESERVE */
    }

    // A message is accepted whole, behind everything accepted before it, or not at all.
    fn queue(&mut self, payload: Payload, Ghost(chunk): Ghost<Chunk>) -> (r: Result<(), Error>)
        requires old(self).wf(&chunk), payload.bytes().len() <= usize::MAX - 14,
            // A server never stores a masking key: reserve adds none, encoding only takes.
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
    {
        /* LOAD */
    }

    // One completion: the cursor moves by what the stream took, never over a
    // suffix that it did not take.
    fn sent(&mut self, chunk: &mut Chunk, result: Option<Result<Sent, ErrorKind>>) -> (r: Result<(), Error>)
        requires old(self).wf(old(chunk)),
            result matches Some(Ok(Sent::Flushed)) ==> old(chunk).sent == old(chunk).bytes@.len(),
        ensures final(self).wf(final(chunk)), final(chunk).bytes@ == old(chunk).bytes@,
            match result {
                Some(Ok(Sent::Flushed)) => r is Ok && final(chunk).done() && final(self).delivered == old(chunk).messages
                    && final(self).shutdown == old(self).shutdown,
                Some(Ok(Sent::Bytes(n))) if 0 < n <= old(chunk).rest().len() => r is Ok
                    && final(chunk).rest() == old(chunk).rest().skip(n as int)
                    && final(self).shutdown == old(self).shutdown && final(self).frames == old(self).frames,
                _ => *final(chunk) == *old(chunk) && final(self).shutdown.stop is Some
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

    fn apply(&mut self, event: Event, Ghost(chunk): Ghost<Chunk>) -> (r: Option<Message>)
        requires old(self).wf(&chunk), event.bounded(usize::MAX),
        ensures final(self).wf(&chunk), final(self).frames.queue == old(self).frames.queue,
            r == match event { Event::Message(m) => Some(m), _ => None },
            final(self).shutdown.peer_closed == (old(self).shutdown.peer_closed || event is Close),
            final(self).frames.closing == (old(self).frames.closing || event is Close),
            event is Close && !old(self).frames.closing && old(self).closing.handshake() is None
                ==> final(self).closing.handshake() is Some || exists|t: Instant|
                    #[trigger] waits::after(t, Some(old(self).close_timeout)) is None,
    {
        /* APPLY */
    }
}

// The receiving side: the decoder, unread input and the wait for a message.
struct Input { bytes: Vec<u8>, start: usize }
enum Step { Message(Message), Again, NeedInput }
struct Inbound { decoder: Decoder, input: Input, waited: Duration, received: Instant, ended: Option<Outcome> }

impl Inbound {
    spec fn wf(&self) -> bool {
        self.decoder.failed() is None ==> self.decoder.wf()
    }

    // Input is consumed only as far as the decoder accepted it, and the limit of
    // a message runs on across its fragments and the controls between them.
    fn step(&mut self, out: &mut Outbound, Ghost(chunk): Ghost<Chunk>) -> (r: Step)
        requires old(self).wf(), old(out).wf(&chunk), old(self).input.start <= old(self).input.bytes@.len(),
            old(self).decoder.failed() is Some || old(self).decoder.wf(),
        ensures final(self).wf(), final(out).wf(&chunk),
            final(self).ended == old(self).ended, final(out).frames.queue == old(out).frames.queue,
            (r is NeedInput) == (old(self).input.start == old(self).input.bytes@.len()),
            r is NeedInput ==> *final(self) == *old(self) && *final(out) == *old(out),
            final(self).waited == old(self).waited || (final(self).waited == 0 && final(self).decoder.idle()),
    {
        /* STEP */
    }

    // A read is recorded only if its count is what was appended.
    fn received_read(&mut self, result: Result<usize, ErrorKind>)
        ensures final(self).input == old(self).input, final(self).decoder == old(self).decoder,
            final(self).waited == old(self).waited,
            match result {
                Ok(n) if n == 0 => final(self).ended == Some(Outcome::Eof),
                Ok(n) if n == old(self).input.bytes@.len() => final(self).ended == old(self).ended,
                Ok(n) => final(self).ended == Some(Outcome::Io(INVALID_DATA)),
                Err(e) => final(self).ended == Some(Outcome::Io(e)) && final(self).received == old(self).received,
            },
    {
        /* RECEIVED */
    }
}
}
