#![feature(allocator_ext, proc_macro_hygiene)]
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "support/text.rs"]
mod text;
#[path = "../src/utf8.rs"]
mod utf8;
#[path = "../src/message.rs"]
mod message;
use message::{CloseCode, CloseFrame, Message};
#[path = "../src/frame.rs"]
mod frame;
use frame::{rules, ProtocolError};
type ErrorKind = u32;
// Observe an I/O error by kind. Handshake payloads are unreachable here.
type IoError = ErrorKind;
type HandshakeError = ();
type HeadError = ();
type Rejection = ();
#[path = "../src/public_error.rs"]
mod public_error;
use public_error::Error;
type Instant = u128;
type Duration = u128;
#[path = "../src/shutdown.rs"]
mod shutdown;
use shutdown::Outcome;
use std::task::Poll;
#[path = "../src/waits.rs"]
mod waits;
#[path = "../../verus-async/proofs/shared/poll.rs"]
mod poll;
#[path = "support/ws_wait.rs"]
mod service;
#[path = "support/ws_header.rs"]
mod wire_lemma;
#[path = "support/ws_stream.rs"]
mod stream;
#[path = "../src/chunk.rs"]
mod chunk;
#[path = "../src/outgoing.rs"]
mod outgoing;
use vstd::prelude::*;
use outgoing::*;
use frame::{Decoder, Event, Role, Opcode};
fn main() {}

verus! {
// Compare outcomes within each API: receive and send can both report a close timeout.
fn distinguish(a: Outcome, b: Outcome, x: Option<shutdown::Stop>, y: Option<shutdown::Stop>) {
    let io = |k: ErrorKind| -> (e: IoError) ensures e == k { k };
    let left = a.report(io);
    let right = b.report(io);
    assert((left == right) == (a == b));
    let first = shutdown::usable(x, io);
    let second = shutdown::usable(y, io);
    assert((first == second) == (x == y));
}

fn receive(d: &mut Decoder, input: &mut [u8], start: &mut usize, f: &mut Frames)
    requires old(d).wf(), old(f).wf(), *old(start) <= old(input).len(),
    ensures final(f).wf(), final(f).queue == old(f).queue,
{
    let mut closed = false;
    let mut peer = None;
    match d.buffered(input,start) {
        Ok(Some(e)) => {
            assert(e.bounded(usize::MAX));
            f.apply(e,false,&mut closed,&mut peer);
        },
        Ok(_) => (),
        Err(error) => {
            let mut state = shutdown::Shutdown::new();
            let started = f.reject(&mut state,error);
            let phase = state.phase();
            assert(phase == shutdown::Phase::Failed(error));
            assert(d.failed() == Some(error));
            assert(started ==> f.close.unwrap().unwrap().status().wire() == error.refusal());
        },
    }
}

type Keys = Vec<[u8;4]>;
enum Action {
    Send(Vec<u8>, bool, Keys), Ping(Vec<u8>), KeepAlive,
    Local(Option<CloseFrame>), Peer(Option<CloseFrame>), Reject(ProtocolError),
    Load(Keys), Write(usize), Flush, Stop, Cancel,
}

// Events are in reverse order so arbitrary owned payloads can be moved.
// A successful reservation supplies fresh keys; failed reservation on load
// is Stop. Callback failures may stop output even with a write outstanding.
fn history(mut events: Vec<Action>, role: Role, size: usize)
    requires size > 0,
{
    let mut frames = Frames::new(role);
    let mut chunk = chunk::Chunk::<u64>::empty();
    let mut stopped = false;
    let mut state = shutdown::Shutdown::new();
    let mut peer_closed = false;
    let mut peer = None;
    let mut closed = false;
    let mut delivered = 0;
    let ghost mut first: Option<Option<CloseFrame>> = None;
    let ghost mut issued = 0int;
    let ghost mut owed = Seq::<Vec<u8>>::empty();
    let ghost mut accepted = Seq::<u8>::empty();
    let ghost mut scheduled = Seq::<u8>::empty();
    let ghost mut loaded = Seq::<u8>::empty();
    let ghost mut sent = Seq::<u8>::empty();
    while events.len() > 0
        invariant
            size > 0, state.stop.is_some() == stopped,
            frames.wf() || (stopped && frames.closing), frames.encoder.side() == role,
            frames.closing == first.is_some(),
            0 <= issued <= 1, frames.encoder.stopped() == (issued == 1),
            issued == 1 ==> frames.closing,
            !stopped && issued == 0 ==> frames.close == first,
            !stopped ==> frames.pongs@ == owed && bounded(owed),
            !stopped ==> scheduled + frames.queue@ == accepted,
            chunk.sent <= chunk.bytes.len(), sent + chunk.rest() == loaded,
            sent.is_prefix_of(loaded),
        decreases events.len(),
    {
        match events.pop().unwrap() {
            Action::Stop => {
                state.halt(shutdown::Stop::Ended);
                frames.discard_frames();
                stopped = true;
            },
            Action::Cancel => (),
            Action::Send(b,text,mut keys) => if !stopped && frames.accepting() && b.len() <= usize::MAX-14 {
                let n = needed(b.len(),size);
                let reserved = match role { Role::Client => keys.len() >= n, Role::Server => keys.is_empty() };
                if reserved {
                    assert(issued == 0);
                    let op = if text { Opcode::Text } else { Opcode::Binary };
                    proof { accepted = accepted + data(b@,size as nat,op,keys@); }
                    frames.append(&mut keys,&b,size,op);
                    assert(scheduled + frames.queue@ =~= accepted);
                }
            },
            Action::Ping(p) => if p.len() <= 125 {
                frames.apply(Event::Ping(p),stopped,&mut peer_closed,&mut peer);
                proof {
                    if first.is_none() {
                        owed = (if owed.len() == 16 { owed.skip(1) } else { owed }).push(p);
                    }
                }
            },
            Action::KeepAlive => if !frames.closing { frames.ping = true; },
            Action::Local(c) => {
                let valid = match &c { Some(f) => f.reason().as_bytes().len() <= 123, None => true };
                if valid {
                    let started = frames.start(c,stopped);
                    assert(started == first.is_none());
                    proof { if first.is_none() { first = Some(c); } }
                }
            },
            Action::Reject(error) => {
                let started = frames.reject(&mut state,error);
                assert(started == first.is_none());
                assert(started && !stopped ==> frames.close.unwrap().unwrap().status().wire() == error.refusal());
                proof { if started { first = if stopped { Some(None) } else { frames.close }; } }
            },
            Action::Peer(c) => {
                let (_,started) = frames.apply(Event::Close(c),stopped,&mut peer_closed,&mut peer);
                assert(started == first.is_none());
                assert(peer_closed && peer == c);
                if started && !stopped {
                    let ghost response = frames.close.unwrap();
                    assert(response.is_some() == c.is_some());
                    assert(c.is_some() ==> response.unwrap().status() == c.unwrap().status() && response.unwrap().bytes().len() == 0);
                }
                proof { if first.is_none() { first = if stopped { Some(None) } else { frames.close }; } }
            },
            Action::Load(mut keys) => if !stopped && matches!(frames.next(&chunk), Next::Load) {
                let reserved = match role { Role::Client => keys.len() >= frames.pongs.len()+2, Role::Server => keys.is_empty() };
                if reserved {
                    assert(issued == 0);
                    let ghost before = frames;
                    let ghost k = keys@;
                    proof { answer_limit(owed,k); }
                    assert(answers(owed,k).len() <= 2096);
                    assert(chunk.rest() =~= seq![]);
                    let bytes = chunk.recycle();
                    frames.load(&mut keys,bytes,&mut chunk,0);
                    assert(chunk.rest() =~= before.batch(k));
                    assert(chunk.closes == first.is_some());
                    proof {
                        scheduled = scheduled + before.queue@;
                        loaded = loaded + before.batch(k);
                        owed = seq![];
                        if chunk.closes { issued = issued + 1; }
                    }
                    assert(sent =~= loaded.take(sent.len() as int));
                }
            },
            Action::Write(n) => {
                let offered = chunk.remaining();
                let ghost b = offered@;
                if chunk.advance(n) {
                    proof {
                        sent = sent + b.take(n as int);
                        assert(sent + chunk.rest() =~= loaded);
                        assert(sent =~= loaded.take(sent.len() as int));
                    }
                }
            },
            Action::Flush => if chunk.remaining().len() == 0 {
                chunk.flushed(&mut delivered,&mut closed);
                assert(chunk.rest() =~= seq![]);
            },
        }
    }
}
}
