//! scripts/http-links.py puts the HTTP/2 mailbox methods here, around the real
//! queue, slot, page and ledger steps. The mutex, the budget and a command's
//! bytes are models.
#![allow(unused_imports, unused_mut, unused_variables, unused_assignments, dead_code)]
#![feature(proc_macro_hygiene, allocator_ext)]
mod output {
    use vstd::prelude::*;
    verus! {
    pub uninterp spec fn bytes<P>(p: P) -> Seq<u8>;
    pub trait Payload: Sized {
        fn data(&self) -> (b: &[u8]) ensures b@ == bytes(*self);
    }
    }
}
#[path = "crates/ritsu-http/src/h2/slot.rs"]
mod slot;
#[path = "crates/ritsu-http/src/h2/locked.rs"]
mod locked;
#[path = "crates/ritsu-http/src/h2/request_pages.rs"]
mod request_pages;
#[path = "crates/ritsu-http/src/h2/ledger.rs"]
mod ledger;
use output::{bytes, Payload};
use request_pages::{unread, positioned};
use locked::{packed, stored, size, waiting};
use slot::Slot;
use std::collections::VecDeque;
use vstd::prelude::*;
fn main() {}

verus! {
const PAGE: usize = 16384;

// A charge is returned when its owner is destroyed, once. Nothing copies it.
pub struct Charge { pub n: usize }
struct Budget;
impl Budget {
    #[verifier::external_body]
    fn reserve(&self, n: usize, output: bool) -> (r: Option<Charge>)
        ensures r is Some ==> r->0.n == n,
    { unimplemented!() }
    #[verifier::external_body]
    fn queue(&self, n: usize) -> (r: Result<Option<Charge>, ()>)
        ensures r is Ok && r->Ok_0 is Some ==> r->Ok_0->0.n == n,
    { unimplemented!() }
}

pub struct Command { pub headers: bool, pub end: bool, pub data: Vec<u8>, pub charge: Option<Charge> }
impl Payload for Command {
    #[verifier::external_body]
    fn data(&self) -> (b: &[u8]) ensures b@ == bytes(*self), b@ == self.data@ { unimplemented!() }
}
#[verifier::external_body]
proof fn command_bytes(c: Command) ensures bytes(c) == c.data@ {}

#[verifier::external_body]
fn take_bytes(data: &mut Vec<u8>) -> (r: Vec<u8>)
    ensures r@ == old(data)@, final(data)@.len() == 0,
{ unimplemented!() }

impl Command {
    // A command owns one charge for exactly its bytes. A full queue leaves the
    // data with the sender.
    fn piece(b: &Budget, headers: bool, end: bool, data: &mut Vec<u8>) -> (r: Result<Option<Command>, ()>)
        ensures match r {
            Ok(Some(c)) => c.data@ == old(data)@ && c.headers == headers && c.end == end
                && (c.charge is Some) == (old(data)@.len() != 0)
                && (c.charge is Some ==> c.charge->0.n == old(data)@.len()),
            _ => final(data)@ == old(data)@,
        },
    {
        /* PIECE */
    }
}

fn take_flag(flag: &mut bool) -> (r: bool)
    ensures r == *old(flag), !*final(flag),
{
    let r = *flag;
    *flag = false;
    r
}

pub assume_specification<T, A: std::alloc::Allocator>[VecDeque::<T, A>::back](q: &VecDeque<T, A>) -> (r: Option<&T>)
    ensures r == (if q@.len() == 0 { None::<&T> } else { Some(&q@.last()) });

struct State {
    pages: VecDeque<(Vec<u8>, Charge)>, offset: usize, through: u32, eof: bool, lost: bool,
    queue: [Option<Command>; 2], waiting: bool, active: usize, slot: Slot<Command>, started: bool,
}
enum Sent { Terminal, Queued, Wait(bool) }
impl State {
    // The response side: at most 32 KiB, the pieces on the wire included.
    spec fn out(&self) -> bool {
        packed(self.queue) && self.active + stored(self.queue, self.slot) <= 32768
    }
    // The request side. A failed store leaves no page, and the stream ends.
    spec fn pages_wf(&self) -> bool {
        positioned(self.pages@, self.offset as int)
            && forall|i: int| 0 <= i < self.pages@.len() ==> self.pages@[i].0.len() <= PAGE
    }

    fn take_command(&mut self, held: usize) -> (r: (Option<Command>, bool))
        requires old(self).out(), held <= old(self).active,
        ensures final(self).out(), final(self).active == held + size(r.0),
            waiting(old(self).queue, old(self).slot) == locked::one(r.0) + waiting(final(self).queue, final(self).slot),
            final(self).pages == old(self).pages, final(self).offset == old(self).offset,
    {
        /* TAKE */
    }

    // A written piece gives back its bytes once, and only an idle stream
    // takes the next command.
    fn written(&mut self, len: usize, terminal: bool) -> (r: (Option<Command>, bool))
        requires old(self).out(), len <= old(self).active,
        ensures final(self).out(),
            final(self).active == old(self).active - len + size(r.0),
            r.0 is Some ==> old(self).active == len && !terminal,
            waiting(old(self).queue, old(self).slot) == locked::one(r.0) + waiting(final(self).queue, final(self).slot),
    {
        /* WRITTEN */
    }

    // send_piece under the lock: what room() measured is what enqueue() extends.
    fn send_locked(&mut self, b: &Budget, headers: bool, end: bool, data: &mut Vec<u8>, own_started: bool)
        -> (r: Result<Sent, ()>)
        requires old(self).out(), old(data)@.len() <= PAGE,
        ensures final(self).out(), final(self).active == old(self).active,
            final(self).pages == old(self).pages,
            r is Ok && !(r->Ok_0 is Wait) ==> {
                &&& old(self).slot == Slot::<Command>::Empty
                &&& stored(final(self).queue, final(self).slot) == stored(old(self).queue, old(self).slot) + old(data)@.len()
            },
            !(r is Ok && !(r->Ok_0 is Wait)) ==> final(self).queue == old(self).queue
                && final(self).slot == old(self).slot && final(data)@ == old(data)@,
    {
        /* SEND */
    }

    fn discard(&mut self)
        ensures final(self).pages@.len() == 0, final(self).lost == (!old(self).eof || old(self).pages@.len() != 0),
            final(self).active == old(self).active, final(self).slot == old(self).slot, final(self).queue == old(self).queue,
    {
        /* DISCARD */
    }

    fn needs_page(&self) -> (r: bool)
        ensures r == (self.pages@.len() == 0 || self.pages@.last().0@.len() == PAGE),
    {
        /* NEEDS */
    }

    // A page moves from the wire buffer only with its own charge.
    fn install(&mut self, budget: &Budget, buf: &mut Vec<u8>, len: usize, end: bool) -> (r: Result<(), ()>)
        requires len <= old(buf)@.len(),
        ensures r is Ok ==> {
                &&& final(self).pages@.len() == old(self).pages@.len() + 1
                &&& final(self).pages@.drop_last() == old(self).pages@
                &&& final(self).pages@.last().0@ == old(buf)@.take(len as int)
                &&& final(self).pages@.last().1.n == PAGE
                &&& final(self).eof == end && final(self).offset == old(self).offset
            },
            r is Err ==> final(self).pages_wf() && final(self).pages@.len() == 0 && final(self).eof == old(self).eof
                && *final(buf) == *old(buf),
    {
        /* INSTALL */
    }

    // The installed page extends the unread bytes by exactly the frame's.
    fn installed(&mut self, budget: &Budget, buf: &mut Vec<u8>, len: usize, end: bool) -> (r: Result<(), ()>)
        requires old(self).pages_wf(), 0 < len <= old(buf)@.len(), len <= PAGE,
        ensures r is Err ==> final(self).pages_wf(), r is Ok ==> final(self).pages_wf() && unread(final(self).pages@, final(self).offset as int)
            == unread(old(self).pages@, old(self).offset as int) + old(buf)@.take(len as int),
    {
        let r = self.install(budget, buf, len, end);
        proof {
            if r is Ok {
                let p = self.pages@.last();
                assert(self.pages@ =~= old(self).pages@.push(p));
                request_pages::append(old(self).pages@, self.offset as int, p);
                assert forall|i: int| 0 <= i < self.pages@.len() implies self.pages@[i].0.len() <= PAGE by {
                    if i < old(self).pages@.len() { assert(self.pages@[i] == old(self).pages@[i]); }
                }
            }
        }
        r
    }

    fn push(&mut self, budget: &Budget, data: &[u8], end: bool) -> (r: Result<(), ()>)
        requires old(self).pages_wf(),
        ensures r is Ok ==> {
                &&& final(self).pages_wf()
                &&& unread(final(self).pages@, final(self).offset as int)
                    == unread(old(self).pages@, old(self).offset as int) + data@
                &&& final(self).eof == end
            },
            r is Err ==> final(self).pages_wf() && final(self).pages@.len() == 0 && final(self).eof == old(self).eof,
    {
        /* PUSH */
    }

    fn read(&mut self, dst: &mut [u8]) -> (r: Result<Option<usize>, ()>)
        requires old(self).pages_wf(), old(self).through + unread(old(self).pages@, old(self).offset as int).len() <= u32::MAX,
        ensures
            (r is Err) == (old(self).lost || old(self).slot == Slot::<Command>::Closed),
            r is Err ==> final(self).pages == old(self).pages && final(self).through == old(self).through
                && final(dst)@ == old(dst)@,
            r is Ok ==> {
                let n = final(self).through - old(self).through;
                &&& 0 <= n <= old(dst)@.len()
                &&& r->Ok_0 is Some ==> r->Ok_0->0 == n
                &&& unread(old(self).pages@, old(self).offset as int)
                    == final(dst)@.take(n) + unread(final(self).pages@, final(self).offset as int)
            },
    {
        /* READ */
    }
}
}
