#![feature(allocator_ext, proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "../src/publication.rs"]
mod publication;
use publication::Queued;
#[path = "../src/runtime/queue.rs"]
mod queue;
use queue::Queue;
#[path = "../src/sleep.rs"]
mod sleep;
use std::sync::Mutex;
#[path = "../src/token.rs"]
mod token;
fn main() {}

// One location in the SC order. The production alias is a shared atomic reference.
type Word<'a> = Sc;
type Bits<'a> = Mask;
type Bed<'a> = Location;
verus! {
#[derive(Clone, Copy)]
struct Location { value: bool }
impl Location {
    fn store(&mut self, b: bool, _: Order) ensures final(self).value == b { self.value = b; }
    fn load(&self, _: Order) -> (b:bool) ensures b == self.value { self.value }
}
struct Sc { value: u8 }
enum Order { SeqCst }
use Order::SeqCst;

#[derive(Clone, Copy)]
struct Mask { value: u64 }
impl Mask {
    fn load(&self, _: Order) -> (out: u64) ensures out == self.value { self.value }
    fn fetch_or(&mut self, mask: u64, _: Order) -> (was: u64)
        ensures was == old(self).value, final(self).value == was | mask,
    {
        let was = self.value;
        self.value |= mask;
        was
    }
    fn fetch_and(&mut self, mask: u64, _: Order) -> (was: u64)
        ensures was == old(self).value, final(self).value == was & mask,
    {
        let was = self.value;
        self.value &= mask;
        was
    }
}

impl Sc {
    fn swap(&mut self, next: u8, _: Order) -> (was: u8)
        ensures was == old(self).value, final(self).value == next,
    {
        let was = self.value;
        self.value = next;
        was
    }

    fn compare_exchange(&mut self, expected: u8, next: u8, _: Order, _: Order) -> (r: Result<u8,u8>)
        ensures r is Ok <==> old(self).value == expected,
            final(self).value == if old(self).value == expected { next } else { old(self).value },
    {
        if self.value == expected {
            self.value = next;
            Ok(expected)
        } else {
            Err(self.value)
        }
    }
}

// Waiting extends from a successful CAS until take, even on a timeout.
// Debt means a ring was requested for this wait, not that it has run.
spec fn safe(value: u8, waiting: bool, pending: bool, debt: bool) -> bool {
    value == (if pending { 2u8 } else if waiting { 1u8 } else { 0u8 })
    && (debt == (waiting && pending))
}

proof fn initial() ensures safe(token::EMPTY, false, false, false) {}

// Arming or a successful asleep check starts a window that ends at take.
// Other workers may change their bits freely. A publisher still between
// enqueue and tell carries a Queued, counted by the window below.
spec fn covered(bits: Mask, w: usize, told: bool, call: bool, pending: bool) -> bool {
    let armed = bits.value & (1u64 << w) != 0;
    &&& told ==> !armed
    &&& !armed ==> call || pending
}

fn enter(bits: &mut Mask, w: usize, Ghost(pending): Ghost<bool>)
    requires w < 64,
    ensures covered(*final(bits), w, false, false, pending),
{
    let ghost x = bits.value;
    token::arm(bits, w);
    proof {
        let j = w as u64;
        assert((x | (1u64 << j)) & (1u64 << j) != 0) by(bit_vector) requires j < 64u64;
    }
}

fn recheck(bits: Mask, w: usize, Ghost(pending): Ghost<bool>) -> (go: bool)
    requires w < 64,
    ensures go ==> covered(bits, w, false, false, pending),
{
    token::sees(bits, w)
}

proof fn cleared(x: u64, i: u64, j: u64)
    requires i < 64, j < 64,
    ensures ((x & !(1u64 << i)) & (1u64 << j) != 0) == (i != j && x & (1u64 << j) != 0),
{
    assert(((x & !(1u64 << i)) & (1u64 << j) != 0) == (i != j && x & (1u64 << j) != 0)) by(bit_vector)
        requires i < 64u64, j < 64u64;
}

fn tell(bits: &mut Mask, target: usize, w: usize, Ghost(told): Ghost<bool>,
        Ghost(call): Ghost<bool>, Ghost(pending): Ghost<bool>) -> (wake: bool)
    requires target < 64, w < 64, covered(*old(bits), w, told, call, pending),
    ensures covered(*final(bits), w, told || target == w, call || (target == w && wake), pending),
{
    proof { cleared(bits.value, target as u64, w as u64); }
    token::claim(bits, target)
}

proof fn no_silent_sleep(bits: Mask, w: usize, value: u8, call: bool, pending: bool, debt: bool)
    requires covered(bits, w, true, call, pending), safe(value, true, pending, debt),
    ensures call || debt,
{}

// At a cut between an empty locked observation and the owner's next take,
// each publication has either returned a Queued still in flight, or told.
// Coalescing covers the whole interval, not just the first push.
spec fn window(bits:Mask, w:usize, issued:nat, outstanding:nat, call:bool, pending:bool) -> bool {
    outstanding <= issued && covered(bits,w,outstanding < issued,call,pending)
}

// Guards protect representable lengths. The separate space premise on
// producers is the allocation bound, not a property of lock acquisition.
spec fn fits<T,R>(q:&Queue<T,R>) -> bool { q.size() <= usize::MAX }

fn initial_queue<T,R>(roll:R) -> (q:Queue<T,R>)
    ensures fits(&q), q.size() == 0, !q.closed,
{
    Queue::new(roll)
}

// No reliance on a relaxed length hint. A successful locked recheck is
// the start cut even when a previous notification has not been consumed.
fn observe<T,R>(m:&Mutex<Queue<T,R>>, bits:Mask, w:usize, Ghost(pending):Ghost<bool>) -> (empty:bool)
    requires w < 64,
        forall|q:&Queue<T,R>| #[trigger] std_specs::protects(m,q) ==> fits(q),
    ensures empty ==> window(bits,w,0,0,false,pending),
{
    let Ok(g) = m.lock() else { return false; };
    let n = g.len();
    if n != 0 { return false; }
    assert(std_specs::guarded(&g).size() == 0);
    token::sees(bits,w)
}

// An arbitrary prefix of prior publications can be in flight. A rejection
// mints no obligation. No teller needs the guard after the append.
fn publish<T,R>(m:&Mutex<Queue<T,R>>, w:usize, task:T, pinned:bool,
        bits:Mask, Ghost(issued):Ghost<nat>, Ghost(left):Ghost<nat>,
        Ghost(call):Ghost<bool>, Ghost(pending):Ghost<bool>) -> (r:Result<Queued,T>)
    requires w < 64, window(bits,w,issued,left,call,pending),
        forall|q:&Queue<T,R>| #[trigger] std_specs::protects(m,q) ==> q.size() < usize::MAX,
    ensures r is Ok ==> r->Ok_0.target() == w && window(bits,w,issued+1,left+1,call,pending),
        r is Err ==> r->Err_0 == task && window(bits,w,issued,left,call,pending),
{
    let Ok(mut g) = m.lock() else { return Err(task); };
    let ghost before = *std_specs::guarded(&g);
    let r = g.give(w,task,pinned);
    let ghost after = *std_specs::guarded(&g);
    assert(fits(&after));
    assert(r is Ok ==> after.size() == before.size()+1 && after.bag() == before.bag().insert(task));
    match r {
        Ok(mark) => Ok(mark.after_unlock(g)),
        Err(back) => Err(back),
    }
}

fn batch<T,R>(m:&Mutex<Queue<T,R>>, w:usize, tasks:&mut Vec<T>,
        bits:Mask, Ghost(issued):Ghost<nat>, Ghost(left):Ghost<nat>,
        Ghost(call):Ghost<bool>, Ghost(pending):Ghost<bool>) -> (r:Option<Queued>)
    requires w < 64, window(bits,w,issued,left,call,pending),
        forall|q:&Queue<T,R>| #[trigger] std_specs::protects(m,q) ==> q.size()+old(tasks)@.len() <= usize::MAX,
    ensures r is Some ==> r->0.target() == w && final(tasks)@.len() == 0 && window(bits,w,issued+1,left+1,call,pending),
        r is None ==> *final(tasks) == *old(tasks) && window(bits,w,issued,left,call,pending),
{
    let Ok(mut g) = m.lock() else { return None; };
    let ghost before = *std_specs::guarded(&g);
    let r = g.hand(w,tasks);
    let ghost after = *std_specs::guarded(&g);
    assert(fits(&after));
    assert(r is Some ==> after.size() == before.size() + old(tasks)@.len());
    match r {
        Some(mark) => Some(mark.after_unlock(g)),
        None => None,
    }
}

fn settle(bits:&mut Mask, mark:Queued, w:usize, Ghost(issued):Ghost<nat>, Ghost(left):Ghost<nat>,
        Ghost(call):Ghost<bool>, Ghost(pending):Ghost<bool>) -> (r:Result<sleep::Wake,sleep::Busy>)
    requires w < 64, mark.target() == w, 0 < left, window(*old(bits),w,issued,left,call,pending),
    ensures window(*final(bits),w,issued,(left-1) as nat,call || r is Ok,pending),
        r is Ok ==> r->Ok_0.worker == w,
{
    proof { cleared(bits.value, w as u64, w as u64); }
    sleep::tell(bits,mark)
}

proof fn sleeping_after_push(bits:Mask,w:usize,issued:nat,left:nat,call:bool,pending:bool,
        value:u8,debt:bool)
    requires issued > 0, window(bits,w,issued,left,call,pending), safe(value,true,pending,debt),
    ensures left > 0 || call || debt,
{
    if left == 0 { no_silent_sleep(bits,w,value,call,pending,debt); }
}

fn park_at(bed:&mut Location, word:&mut Sc, in_queue:bool) -> (wait:bool)
    requires old(word).value == 0 || old(word).value == 2,
    ensures wait ==> final(word).value == 1 && final(bed).value == in_queue,
        !wait ==> final(word).value == 2,
{
    sleep::make_bed(bed,in_queue);
    token::try_park(word)
}

fn dispatch(word:&mut Sc, wake:sleep::Wake, w:usize, Ghost(waiting):Ghost<bool>,
        Ghost(pending):Ghost<bool>, Ghost(debt):Ghost<bool>, bits:Mask,
        Ghost(issued):Ghost<nat>, Ghost(left):Ghost<nat>) -> (r:Option<sleep::Ring>)
    requires wake.worker == w, safe(old(word).value,waiting,pending,debt),
        window(bits,w,issued,left,true,pending),
    ensures safe(final(word).value,waiting,true,debt || r is Some),
        window(bits,w,issued,left,false,true),
        waiting && issued > 0 ==> debt || r is Some,
        r.is_some() == (waiting && !debt), r is Some ==> r->0.worker == w,
{
    sleep::set_token(word,wake.worker)
}

// A route read after take can be stale for the old wait, never a discharge
// for a new one. While the old wait continues only its owner can change bed,
// and it writes that location only before the CAS.
fn route(bed:Location, ring:sleep::Ring, w:usize, in_queue:bool, same_wait:bool) -> (at:sleep::RingAt)
    requires ring.worker == w, same_wait ==> bed.value == in_queue,
    ensures at.worker == w, same_wait ==> at.in_queue == in_queue,
{
    sleep::find(bed,ring)
}

enum Step { Park, Publish, Take }

// Induction over any ordering of publishers and one worker at one seat.
fn step(word: &mut Sc, action: Step, bits: Mask, w: usize, Ghost(told): Ghost<bool>,
        Ghost(call): Ghost<bool>, Ghost(waiting): Ghost<bool>,
        Ghost(pending): Ghost<bool>, Ghost(debt): Ghost<bool>) -> (result: bool)
    requires safe(old(word).value, waiting, pending, debt), action is Park ==> !waiting,
        covered(bits, w, told, call, pending),
    ensures match action {
        Step::Park => result == !pending && safe(final(word).value, result, pending, debt)
            && covered(bits, w, told, call, pending),
        Step::Publish => result == (waiting && !debt)
            && safe(final(word).value, waiting, true, debt || result)
            && covered(bits, w, told, false, true),
        Step::Take => result == pending && safe(final(word).value, false, false, false),
    },
{
    match action {
        Step::Park => token::try_park(word),
        Step::Publish => token::set(word),
        Step::Take => token::take(word),
    }
}
}
