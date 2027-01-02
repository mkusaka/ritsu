//! Complete frames waiting behind the writer's current chunk.
use super::{chunk::Chunk, shutdown::Shutdown};
#[cfg(verus_only)]
use crate::frame::wire;
use crate::{
    frame::{Encoder, Event, Opcode, ProtocolError, Role},
    CloseFrame, Message,
};
use std::collections::VecDeque;
#[cfg(verus_only)]
use vstd::prelude::*;

// A blocked writer keeps the latest answers, at most 2,000 payload bytes.
#[cfg_attr(verus_only, verus_verify)]
const MAX_PONGS: usize = 16;
type Key = [u8; 4];

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Frames {
    pub(crate) encoder: Encoder,
    pub(crate) queue: Vec<u8>,
    pub(crate) pongs: VecDeque<Vec<u8>>,
    pub(crate) ping: bool,
    pub(crate) close: Option<Option<CloseFrame>>,
    pub(crate) closing: bool,
}

#[cfg(verus_only)]
verus! {
pub(crate) open spec fn enough(role: Role, keys: Seq<Key>, n: nat) -> bool {
    if role == Role::Client { keys.len() >= n } else { keys.len() == 0 }
}
pub(crate) open spec fn key(k: Seq<Key>) -> Option<Key> {
    if k.len() == 0 { None } else { Some(k.last()) }
}
pub(crate) open spec fn pop(k: Seq<Key>) -> Seq<Key> {
    if k.len() == 0 { k } else { k.drop_last() }
}
pub(crate) open spec fn count(n: nat, size: nat) -> nat
    decreases n,
{
    if n <= size || size == 0 { 1 } else { 1 + count((n-size) as nat,size) }
}
proof fn ceil(n: nat, size: nat)
    requires size > 0, n > 0,
    ensures count(n,size) == (n-1) / (size as int) + 1, count(n,size) <= n,
    decreases n,
{
    use vstd::arithmetic::div_mod::*;
    if n <= size {
        lemma_basic_div(n-1,size as int);
    } else {
        ceil((n-size) as nat,size);
        lemma_div_plus_one(n-size-1,size as int);
    }
}
pub(crate) open spec fn data(b: Seq<u8>, size: nat, op: Opcode, k: Seq<Key>) -> Seq<u8>
    decreases b.len(),
{
    if b.len() <= size || size == 0 { wire(true,op,b,key(k)) } else {
        wire(false,op,b.take(size as int),key(k)) + data(b.skip(size as int),size,Opcode::Continuation,pop(k))
    }
}
pub(crate) open spec fn status(c: Option<CloseFrame>) -> Seq<u8> {
    match c { None => seq![], Some(f) => seq![(f.status().wire() >> 8) as u8, f.status().wire() as u8] + f.bytes() }
}
pub(crate) open spec fn bounded(p: Seq<Vec<u8>>) -> bool {
    p.len() <= 16 && forall|i:int| 0 <= i < p.len() ==> #[trigger] p[i]@.len() <= 125
}
pub(crate) open spec fn answers(p: Seq<Vec<u8>>, k: Seq<Key>) -> Seq<u8>
    decreases p.len(),
{
    if p.len() == 0 { seq![] } else {
        wire(true, Opcode::Pong, p[0]@, key(k)) + answers(p.skip(1),pop(k))
    }
}
pub(crate) open spec fn left(k: Seq<Key>, n: int) -> Seq<Key> {
    if k.len() == 0 { k } else { k.take(k.len()-n) }
}
pub(crate) proof fn answer_limit(p: Seq<Vec<u8>>, k: Seq<Key>)
    requires bounded(p),
    ensures answers(p,k).len() <= p.len() * 131,
    decreases p.len(),
{
    if p.len() > 0 {
        assert(p[0]@.len() <= 125);
        assert forall|i:int| 0 <= i < p.skip(1).len() implies #[trigger] p.skip(1)[i]@.len() <= 125 by {
            assert(p.skip(1)[i] == p[i+1]);
        }
        answer_limit(p.skip(1),pop(k));
        assert(wire(true,Opcode::Pong,p[0]@,key(k)).len() <= 131);
    }
}
impl Frames {
    pub(crate) open spec fn wf(&self) -> bool {
        &&& bounded(self.pongs@) && !self.encoder.fragmented()
        &&& self.closing == (self.close.is_some() || self.encoder.stopped())
        &&& self.close.is_some() ==> status(self.close.unwrap()).len() <= 125
        &&& self.encoder.stopped() ==> !self.pending_spec()
    }
    pub(crate) open spec fn pending_spec(&self) -> bool {
        self.pongs@.len() > 0 || self.ping || self.close.is_some() || self.queue@.len() > 0
    }
    pub(crate) open spec fn batch(&self, keys: Seq<Key>) -> Seq<u8> {
        let k = left(keys,self.pongs@.len() as int);
        let tail = if self.ping { pop(k) } else { k };
        answers(self.pongs@,keys) + (if self.ping { wire(true,Opcode::Ping,seq![],key(k)) } else { seq![] })
            + self.queue@ + match self.close {
                Some(c) => wire(true,Opcode::Close,status(c),key(tail)), None => seq![],
            }
    }
}
}

#[cfg_attr(verus_only, verus_spec(r => ensures
    r.is_some() == frame.is_some(), status(r).len() <= 2,
    r.is_some() ==> r.unwrap().status() == frame.unwrap().status() && r.unwrap().bytes().len() == 0,
))]
pub(crate) fn reply(frame: &Option<CloseFrame>) -> Option<CloseFrame> {
    Some(frame.as_ref()?.reply())
}

#[cfg_attr(verus_only, verus_spec(r => requires size > 0, ensures r == count(n as nat,size as nat)))]
pub(crate) fn needed(n: usize, size: usize) -> usize {
    #[cfg(verus_only)]
    proof! { if n > 0 { ceil(n as nat,size as nat); } }
    n.saturating_sub(1) / size + 1
}

#[cfg_attr(verus_only, verus_spec(requires
    !old(encoder).stopped(), enough(old(encoder).side(),old(keys)@,1),
    payload.len() <= usize::MAX - 14,
    match op {
        Opcode::Close | Opcode::Ping | Opcode::Pong => fin && payload.len() <= 125 && !old(encoder).fragmented(),
        _ => (op == Opcode::Continuation) == old(encoder).fragmented(),
    },
    ensures final(encoder).side() == old(encoder).side(), final(encoder).stopped() == (op == Opcode::Close),
        final(encoder).fragmented() == !fin, final(keys)@ == pop(old(keys)@),
        final(out)@ == old(out)@ + wire(fin,op,payload@,key(old(keys)@)),
))]
fn emit(
    encoder: &mut Encoder,
    keys: &mut Vec<Key>,
    fin: bool,
    op: Opcode,
    payload: &[u8],
    out: &mut Vec<u8>,
) {
    let key = keys.pop();
    encoder
        .encode(fin, op, payload, key, out)
        .expect("callers reserve keys and keep frames in order");
}

#[cfg_attr(verus_only, verus_verify)]
pub(crate) enum Next {
    Resume,
    Idle,
    Load,
}

#[cfg_attr(verus_only, verus_verify)]
#[allow(clippy::len_zero)] // vstd specifies VecDeque::len but not is_empty.
impl Frames {
    #[cfg_attr(verus_only, verus_spec(r => ensures
        (r is Resume) == !chunk.done(),
        (r is Idle) == (chunk.done() && !self.pending_spec()),
        (r is Load) == (chunk.done() && self.pending_spec())))]
    pub(crate) fn next<T>(&self, chunk: &Chunk<T>) -> Next {
        if !chunk.is_done() {
            Next::Resume
        } else if self.pending() {
            Next::Load
        } else {
            Next::Idle
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures r.wf(), !r.pending_spec(), !r.closing, r.encoder.side() == role))]
    pub(crate) fn new(role: Role) -> Self {
        Self {
            encoder: Encoder::new(role),
            queue: Vec::new(),
            pongs: VecDeque::new(),
            ping: false,
            close: None,
            closing: false,
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures r == !self.closing))]
    pub(crate) fn accepting(&self) -> bool {
        !self.closing
    }

    #[cfg_attr(verus_only, verus_spec(ensures !final(self).pending_spec(),
        final(self).encoder == old(self).encoder, final(self).closing == old(self).closing))]
    pub(crate) fn discard_frames(&mut self) {
        self.queue = Vec::new();
        self.pongs = VecDeque::new();
        self.ping = false;
        self.close = None;
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures r == self.pending_spec()))]
    pub(crate) fn pending(&self) -> bool {
        self.ping || self.pongs.len() != 0 || self.close.is_some() || !self.queue.is_empty()
    }

    #[cfg_attr(verus_only, verus_spec(requires old(self).wf(), !old(self).closing,
        op == Opcode::Text || op == Opcode::Binary, size > 0, bytes.len() <= usize::MAX - 14,
        enough(old(self).encoder.side(),old(keys)@,count(bytes.len() as nat,size as nat)),
        ensures final(self).wf(), !final(self).closing,
        final(self).encoder.side() == old(self).encoder.side(),
        final(self).queue@ == old(self).queue@ + data(bytes@,size as nat,op,old(keys)@),
        final(self).pongs == old(self).pongs, final(self).ping == old(self).ping,
    ))]
    pub(crate) fn append(&mut self, keys: &mut Vec<Key>, bytes: &[u8], size: usize, op: Opcode) {
        let mut rest = bytes;
        let mut opcode = op;
        #[cfg_attr(verus_only, verus_spec(invariant
            size > 0, rest.len() <= usize::MAX - 14,
            !self.closing, self.close.is_none(), self.pongs == old(self).pongs, self.ping == old(self).ping,
            bounded(self.pongs@),
            opcode == Opcode::Text || opcode == Opcode::Binary || opcode == Opcode::Continuation,
            self.encoder.fragmented() == (opcode == Opcode::Continuation), !self.encoder.stopped(),
            self.encoder.side() == old(self).encoder.side(),
            enough(self.encoder.side(),keys@,count(rest.len() as nat,size as nat)),
            self.queue@ + data(rest@,size as nat,opcode,keys@) == old(self).queue@ + data(bytes@,size as nat,op,old(keys)@),
            decreases rest.len(),
        ))]
        loop {
            let (part, tail) = rest.split_at(rest.len().min(size));
            let fin = tail.is_empty();
            #[cfg(verus_only)]
            proof! {
                if fin { assert(part@ =~= rest@); } else {
                    assert(part@ =~= rest@.take(size as int));
                    assert(tail@ =~= rest@.skip(size as int));
                }
            }
            emit(&mut self.encoder, keys, fin, opcode, part, &mut self.queue);
            if fin {
                return;
            }
            rest = tail;
            opcode = Opcode::Continuation;
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => requires
        old(state).stop.is_none() ==> old(self).wf(),
        ensures
        *final(state) == (Shutdown { failure: Some(error), ..*old(state) }),
        r == !old(self).closing, final(self).closing,
        final(state).stop.is_none() ==> final(self).wf(),
        final(self).queue == old(self).queue, final(self).encoder == old(self).encoder,
        final(self).ping == old(self).ping, final(self).pongs == old(self).pongs,
        if r && old(state).stop.is_none() {
            &&& final(self).close is Some
            &&& final(self).close.unwrap() is Some
            &&& final(self).close.unwrap().unwrap().status().wire() == error.refusal()
            &&& final(self).close.unwrap().unwrap().bytes().len() == 0
        } else { final(self).close == old(self).close },
    ))]
    pub(crate) fn reject(&mut self, state: &mut Shutdown, error: ProtocolError) -> bool {
        state.failure = Some(error);
        let frame = CloseFrame::status_only(error.close_code());
        self.start(Some(frame), state.stop.is_some())
    }

    /// The flag arms the close deadline only on the first transition.
    #[cfg_attr(verus_only, verus_spec(r => requires old(self).wf() || (stopped && old(self).closing),
        event.bounded(usize::MAX), ensures
        final(self).wf() || (stopped && final(self).closing),
        final(self).encoder == old(self).encoder, final(self).queue == old(self).queue,
        final(self).ping == old(self).ping,
        r.0 == match event { Event::Message(m) => Some(m), _ => None },
        r.1 == (event is Close && !old(self).closing),
        event is Message ==> *final(self) == *old(self) &&
            *final(peer_closed) == *old(peer_closed) && *final(peer) == *old(peer),
        final(self).closing == (old(self).closing || event is Close),
        *final(peer_closed) == (*old(peer_closed) || event is Close),
        *final(peer) == match event { Event::Close(c) => c, _ => *old(peer) },
        final(self).pongs@ == match event {
            Event::Ping(p) if !old(self).closing => {
                let q = old(self).pongs@;
                (if q.len() == 16 { q.skip(1) } else { q }).push(p)
            }, _ => old(self).pongs@,
        },
        !r.1 || stopped ==> final(self).close == old(self).close,
        r.1 && !stopped ==> final(self).close.is_some() && match *final(peer) {
            None => final(self).close.unwrap().is_none(),
            Some(f) => final(self).close.unwrap().is_some() &&
                final(self).close.unwrap().unwrap().status() == f.status() &&
                final(self).close.unwrap().unwrap().bytes().len() == 0,
        },
    ))]
    pub(crate) fn apply(
        &mut self,
        event: Event,
        stopped: bool,
        peer_closed: &mut bool,
        peer: &mut Option<CloseFrame>,
    ) -> (Option<Message>, bool) {
        match event {
            Event::Message(m) => return (Some(m), false),
            Event::Ping(p) => self.answer(p),
            Event::Pong(_) => (),
            Event::Close(frame) => {
                *peer_closed = true;
                let started = self.start(reply(&frame), stopped);
                *peer = frame;
                return (None, started);
            }
        }
        (None, false)
    }

    #[cfg_attr(verus_only, verus_spec(requires old(self).wf() || old(self).closing, payload.len() <= 125, ensures
        old(self).wf() ==> final(self).wf(), final(self).queue == old(self).queue, final(self).encoder == old(self).encoder,
        final(self).ping == old(self).ping, final(self).close == old(self).close, final(self).closing == old(self).closing,
        final(self).pongs@ == if old(self).closing { old(self).pongs@ } else {
            let p = old(self).pongs@;
            (if p.len() < 16 { p } else { p.skip(1) }).push(payload)
        },
    ))]
    pub(crate) fn answer(&mut self, payload: Vec<u8>) {
        if !self.closing {
            if self.pongs.len() == MAX_PONGS {
                self.pongs.pop_front();
            }
            self.pongs.push_back(payload);
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => requires !stopped ==> old(self).wf(), status(frame).len() <= 125, ensures
        !stopped ==> final(self).wf(), r == !old(self).closing, final(self).closing,
        final(self).close == if old(self).closing || stopped { old(self).close } else { Some(frame) },
        final(self).queue == old(self).queue, final(self).encoder == old(self).encoder,
        final(self).pongs == old(self).pongs, final(self).ping == old(self).ping,
    ))]
    pub(crate) fn start(&mut self, frame: Option<CloseFrame>, stopped: bool) -> bool {
        if self.closing {
            return false;
        }
        self.closing = true;
        if !stopped {
            self.close = Some(frame);
        }
        true
    }

    #[cfg_attr(verus_only, verus_spec(r => requires
        old(self).wf(), old(self).pending_spec(), bytes.len() == 0, old(chunk).done(),
        enough(old(self).encoder.side(), old(keys)@, old(self).pongs@.len()+2),
        ensures final(self).wf(), !final(self).pending_spec(), final(self).closing == old(self).closing,
            final(self).encoder.side() == old(self).encoder.side(),
            final(chunk).bytes@ == old(self).batch(old(keys)@), final(chunk).sent == 0,
            final(chunk).messages == accepted, final(chunk).closes == old(self).close.is_some(),
            !final(chunk).unflushed, r == final(chunk).bytes.len(),
            // A server has no masking keys, before or after.
            old(keys)@.len() == 0 ==> final(keys)@.len() == 0,
    ))]
    pub(crate) fn load<T>(
        &mut self,
        keys: &mut Vec<Key>,
        mut bytes: Vec<u8>,
        chunk: &mut Chunk<T>,
        accepted: u64,
    ) -> usize {
        #[cfg_attr(verus_only, verus_spec(invariant
            bounded(self.pongs@), self.pongs@.len() <= old(self).pongs@.len(),
            self.encoder.side() == old(self).encoder.side(), !self.encoder.stopped(), !self.encoder.fragmented(),
            self.closing == old(self).closing, self.close == old(self).close, self.ping == old(self).ping,
            self.queue == old(self).queue, chunk.done(),
            enough(self.encoder.side(),keys@,self.pongs@.len()+2),
            enough(self.encoder.side(),old(keys)@,old(self).pongs@.len()+2),
            keys@ == left(old(keys)@,old(self).pongs@.len()-self.pongs@.len()),
            bytes@ + answers(self.pongs@,keys@) == answers(old(self).pongs@,old(keys)@),
            decreases self.pongs@.len(),
        ))]
        while self.pongs.len() != 0 {
            #[cfg(verus_only)]
            proof_decl! { let ghost p = self.pongs@; let ghost k = keys@; }
            let payload = self.pongs.pop_front().unwrap();
            emit(
                &mut self.encoder,
                keys,
                true,
                Opcode::Pong,
                &payload,
                &mut bytes,
            );
            #[cfg(verus_only)]
            proof! {
                assert(self.pongs@ =~= p.skip(1));
                assert(keys@ == pop(k));
                assert(keys@ =~= left(old(keys)@,old(self).pongs@.len()-self.pongs@.len()));
                assert(bytes@ + answers(self.pongs@,keys@) =~= answers(old(self).pongs@,old(keys)@));
            }
        }
        if self.ping {
            self.ping = false;
            emit(&mut self.encoder, keys, true, Opcode::Ping, b"", &mut bytes);
        }
        if bytes.is_empty() {
            std::mem::swap(&mut bytes, &mut self.queue);
        } else {
            bytes.append(&mut self.queue);
        }
        let close = self.close.take();
        let closes = close.is_some();
        if let Some(close) = close {
            let payload = match close {
                Some(frame) => frame.to_bytes(),
                None => Vec::new(),
            };
            emit(
                &mut self.encoder,
                keys,
                true,
                Opcode::Close,
                &payload,
                &mut bytes,
            );
        }
        #[cfg(verus_only)]
        proof! { assert(bytes@ =~= old(self).batch(old(keys)@)); }
        let len = bytes.len();
        chunk.install(bytes, accepted, closes);
        len
    }
}
