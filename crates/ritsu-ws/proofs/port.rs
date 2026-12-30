#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../src/chunk.rs"]
mod chunk;
#[path = "../src/port_steps.rs"]
mod port_steps;
use chunk::Chunk;
use port_steps::*;
fn main() {}

verus! {
// A listener rechecks after registration. If that check lets it sleep,
// any later divergence requires a broadcast, even across intervening edits.
fn watch<S:Signals>(signals: &mut S, seen: (Option<u64>,bool), mut current: (Option<u64>,bool),
                    mut edits: Vec<(Option<u64>,bool)>) {
    if stale(seen.0 != current.0,seen.1,current.1) { return; }
    while edits.len() != 0
        invariant changes(*signals) >= changes(*old(signals)),
            current != seen ==> changes(*signals) > changes(*old(signals)),
        decreases edits.len(),
    {
        let next = edits.pop().unwrap();
        signal_change(signals,current.0 != next.0,current.1,next.1);
        current = next;
    }
}

// Both halves contend, cancel and retry in any order. Run from the back so
// that the trace can carry owned buffers without a clone.
enum Action { Acquire, Cancel, Load(Vec<u8>), Write(usize), Flush }
type Port<W> = (W,Chunk<u64>);

spec fn one<W>(a: Option<Port<W>>, b: Option<Port<W>>, c: Option<Port<W>>, w: W,
               sent: Seq<u8>, loaded: Seq<u8>) -> bool {
    &&& (a.is_some() as int) + (b.is_some() as int) + (c.is_some() as int) == 1
    &&& valid(a,w,sent,loaded) && valid(b,w,sent,loaded) && valid(c,w,sent,loaded)
}
spec fn valid<W>(p: Option<Port<W>>, w: W, sent: Seq<u8>, loaded: Seq<u8>) -> bool {
    p.is_some() ==> {
        let (writer,chunk) = p.unwrap();
        &&& writer == w && chunk.sent <= chunk.bytes.len()
        &&& sent + chunk.rest() == loaded
    }
}

fn interleave<W,S:Signals>(writer: W, signals: &mut S, mut trace: Vec<(bool,Action)>) {
    let mut slot = Some((writer,Chunk::<u64>::empty()));
    let mut rx = None;
    let mut tx = None;
    let mut delivered = 0;
    let mut closed = false;
    let ghost mut loaded = Seq::<u8>::empty();
    let ghost mut sent = Seq::<u8>::empty();
    let ghost mut acquisitions = 0int;
    let ghost mut returns = 0int;
    while trace.len() != 0
        invariant one(slot,rx,tx,writer,sent,loaded),
            sent.is_prefix_of(loaded),
            acquisitions == returns + (rx.is_some() as int) + (tx.is_some() as int),
            wakes(*signals).len() >= wakes(*old(signals)).len() + returns,
        decreases trace.len(),
    {
        let (reader,action) = trace.pop().unwrap();
        let held = if reader { &mut rx } else { &mut tx };
        match action {
            Action::Acquire => if held.is_none() {
                *held = take_port(&mut slot);
                proof { if held.is_some() { acquisitions = acquisitions + 1; } }
            },
            Action::Cancel => if held.is_some() {
                let ghost port = *held;
                restore_port(&mut slot,held);
                assert(slot == port && held.is_none());
                release(signals);
                proof { returns = returns + 1; }
            },
            _ => if let Some((_,c)) = held {
                assert(sent + c.rest() == loaded);
                match action {
                    Action::Load(bytes) => if c.is_done() {
                        assert(c.rest() =~= seq![]);
                        let _ = c.recycle();
                        c.install(bytes,0,false);
                        proof { loaded = loaded + bytes@; }
                        assert(c.rest() =~= bytes@);
                    },
                    Action::Write(n) => {
                        let offered = c.remaining();
                        let ghost b = offered@;
                        if c.advance(n) {
                            proof {
                                sent = sent + b.take(n as int);
                                assert(sent + c.rest() =~= loaded);
                            }
                        }
                    },
                    Action::Flush => if c.remaining().len() == 0 {
                        c.flushed(&mut delivered,&mut closed);
                        assert(c.rest() =~= seq![]);
                    },
                    _ => (),
                }
                assert(sent + c.rest() == loaded);
                assert(sent =~= loaded.take(sent.len() as int));
            },
        }
    }
}
}
