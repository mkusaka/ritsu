//! Normal-return turn routing and publication of a completed send failure.
use std::task::Poll;
use vstd::prelude::*;
#[path = "crates/ritsu-tls/src/stream/turn.rs"]
mod turn;
#[path = "crates/ritsu-tls/src/stream/fault.rs"]
mod fault;
fn main() {}

verus! {
struct Home<S, W> {
    stream: Option<S>, next: Option<usize>, waiting: [Option<W>; 2], holder: Option<W>,
}
fn poll_bridge<S,W>(home: &mut Home<S,W>, side: usize, registration: W) -> (out: (Poll<S>, Option<W>, Option<W>))
    requires side < 2,
    ensures out.1 == old(home).waiting@[side as int],
        (out.0 is Ready) == (old(home).stream is Some && (old(home).next is None || old(home).next == Some(side))),
        if out.0 is Ready {
            out.0 == Poll::Ready(old(home).stream.unwrap()) && out.2 is None && final(home).stream is None
        } else {
            final(home).waiting@ == old(home).waiting@.update(side as int, Some(registration))
            && out.2 == old(home).holder && final(home).holder is None
        },
{
    let mut waker = Some(registration);
    /* POLL */
    (result, old, notify)
}

struct Wakers { seen: Option<fault::Fault<u8,u8>> }
impl Wakers {
    fn finish(&mut self, observed: &Option<fault::Fault<u8,u8>>)
        ensures final(self).seen == *observed,
    { self.seen = match observed {
        None => None, Some(fault::Fault::Fresh(e)) => Some(fault::Fault::Fresh(*e)),
        Some(fault::Fault::Reported(k)) => Some(fault::Fault::Reported(*k)),
    }; }
}

struct Sender {
    buffer: Vec<u8>, fault: Option<fault::Fault<u8,u8>>, wakers: Wakers,
}
impl Sender {
    fn complete(&mut self, mut buffer: Vec<u8>, result: Result<(),u8>)
        ensures final(self).buffer@.len() == 0, final(self).wakers.seen == final(self).fault,
            final(self).fault == match result { Ok(()) => old(self).fault, Err(e) => Some(fault::Fault::Fresh(e)) },
    { /* FINISH */ }
}
}
