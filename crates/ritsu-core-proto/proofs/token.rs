#![feature(allocator_ext, proc_macro_hygiene)]
use vstd::prelude::*;
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "../../ritsu/src/core/publication.rs"]
mod publication;
use publication::Queued;
#[path = "../src/runtime/queue.rs"]
mod queue;
use queue::Queue;
#[path = "../../ritsu/src/core/sleep.rs"]
mod sleep;
use std::sync::Mutex;
#[path = "../../ritsu/src/core/token.rs"]
mod token;
use token::{EMPTY, PARKED};
use self::{Location as AtomicBool, Sc as AtomicU8};
#[path = "../../ritsu/src/core/seat.rs"]
mod seat;
#[allow(dead_code, unused_attributes)]
mod task_state;
#[allow(dead_code, unused_attributes)]
mod closing;
include!("support/delivery.rs");
fn main() {}

// One location in the SC order. The production alias is a shared atomic reference.
type Word<'a> = Sc;
type Bits<'a> = Mask;
type Bed<'a> = Location;
verus! {
#[derive(Clone, Copy)]
struct Location { value: bool }
impl Location {
    fn new(value:bool) -> (out:Self) ensures out.value == value { Self { value } }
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
    fn new(value:u8) -> (out:Self) ensures out.value == value { Self { value } }
    fn load(&self, _:Order) -> (out:u8) ensures out == self.value { self.value }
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
    ensures wait == (old(word).value == 0),
        wait ==> final(word).value == 1 && final(bed).value == in_queue,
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

// A proof client holds the actual return values of outstanding publishers.
// The vector is the set of their hands, not a queue added to the runtime.
// All its marks have the same destination, so their order is immaterial.
struct Flight {
    bits: Mask, word: Sc, bed: Location, waiting: bool, destination: bool,
    issued: Ghost<nat>, hands: Vec<Queued>, call: Option<sleep::Wake>,
    ring: Option<sleep::Ring>, endpoint: Option<sleep::RingAt>,
}
impl Flight {
    spec fn requested(&self) -> bool { self.ring is Some || self.endpoint is Some }
    spec fn valid(&self, w:usize) -> bool {
        &&& window(self.bits,w,self.issued@,self.hands@.len(),self.call is Some,self.word.value == 2)
        &&& safe(self.word.value,self.waiting,self.word.value == 2,self.requested())
        &&& forall|i:int| 0 <= i < self.hands@.len() ==> #[trigger] self.hands@[i].target() == w
        &&& self.call is Some ==> self.call->0.worker == w
        &&& self.waiting ==> self.bed.value == self.destination
        &&& self.ring is Some ==> self.ring->0.worker == w && self.endpoint is None
        &&& self.endpoint is Some ==> self.endpoint->0.worker == w && self.endpoint->0.in_queue == self.destination
    }
}

fn begin<T,R>(m:&Mutex<Queue<T,R>>, bits:Mask, word:Sc, bed:Location, w:usize) -> (r:Option<Flight>)
    requires w < 64, word.value == 0 || word.value == 2,
        forall|q:&Queue<T,R>| #[trigger] std_specs::protects(m,q) ==> fits(q),
    ensures r is Some ==> r->0.valid(w) && r->0.issued@ == 0 && !r->0.waiting,
{
    if !observe(m,bits,w,Ghost(word.value == 2)) { return None; }
    Some(Flight { bits, word, bed, waiting:false, destination:false, issued:Ghost(0nat),
        hands:Vec::new(), call:None, ring:None, endpoint:None })
}

// The plain sleep need not test the bit again. A competing claimant can
// already hold the wake when the owner makes its last locked observation.
fn last_look<T,R>(q:&Queue<T,R>,bits:Mask,word:Sc,bed:Location,w:usize,call:Option<sleep::Wake>)
    -> (out:Option<Flight>)
    requires w < 64, fits(q), word.value == 0 || word.value == 2,
        covered(bits,w,false,call is Some,word.value == 2), call is Some ==> call->0.worker == w,
    ensures out.is_some() == (q.size() == 0),
        out is Some ==> out->0.valid(w) && !out->0.waiting && out->0.issued@ == 0
            && out->0.call == call && out->0.word.value == word.value,
{
    if q.len() != 0 { return None; }
    Some(Flight { bits,word,bed,waiting:false,destination:false,issued:Ghost(0nat),
        hands:Vec::new(),call,ring:None,endpoint:None })
}

enum Action<T> { Push(T,bool), Batch, Tell, Park(bool), Claim, Call, Notify, Ring }

// Any number of these steps, in any order, until take ends this wait.
// The induction records concrete obligations, not just a Boolean that a
// notification ought to exist. Unrelated seats are framed by cleared().
fn advance<T,R>(m:&Mutex<Queue<T,R>>, w:usize, f:&mut Flight, tasks:&mut Vec<T>, action:Action<T>)
    -> (back:Option<T>)
    requires w < 64, old(f).valid(w),
        action is Park ==> !old(f).waiting,
        action is Push ==> forall|q:&Queue<T,R>| #[trigger] std_specs::protects(m,q) ==> q.size() < usize::MAX,
        action is Batch ==> forall|q:&Queue<T,R>| #[trigger] std_specs::protects(m,q) ==> q.size()+old(tasks)@.len() <= usize::MAX,
    ensures final(f).valid(w), final(f).issued@ >= old(f).issued@,
        action is Push && back is None ==> final(f).issued@ == old(f).issued@ + 1,
        action is Batch && old(tasks)@.len() > 0 && final(tasks)@.len() == 0 ==> final(f).issued@ == old(f).issued@ + 1,
        action is Tell && old(f).hands@.len() > 0 ==> final(f).hands@.len() + 1 == old(f).hands@.len(),
        action is Claim ==> final(f).call is Some || final(f).word.value == 2,
        ((action is Call && old(f).call is Some) || action is Notify) ==> final(f).word.value == 2
            && (final(f).waiting ==> final(f).requested()),
        action is Park ==> final(f).waiting == (old(f).word.value == 0),
        action is Park && old(f).word.value == 2 ==> !final(f).waiting && final(f).word.value == 2,
        action is Ring && old(f).ring is Some ==> final(f).endpoint is Some && final(f).ring is None,
        old(f).waiting ==> final(f).waiting && final(f).destination == old(f).destination,
        final(f).waiting && final(f).issued@ > 0 ==> final(f).hands@.len() > 0 || final(f).call is Some
            || final(f).ring is Some || (final(f).endpoint is Some && final(f).endpoint->0.worker == w
                && final(f).endpoint->0.in_queue == final(f).destination),
{
    let ghost n = f.issued@;
    let ghost left = f.hands@.len();
    let ghost pending = f.word.value == 2;
    let ghost called = f.call is Some;
    let ghost requested = f.requested();
    let mut back = None;
    match action {
        Action::Push(task,pinned) => match publish(m,w,task,pinned,f.bits,Ghost(n),Ghost(left),Ghost(called),Ghost(pending)) {
            Err(task) => back = Some(task),
            Ok(mark) => { f.hands.push(mark); f.issued = Ghost(n+1); },
        },
        Action::Batch => {
            if let Some(mark) = batch(m,w,tasks,f.bits,Ghost(n),Ghost(left),Ghost(called),Ghost(pending)) {
                f.hands.push(mark);
                f.issued = Ghost(n+1);
            }
        },
        Action::Tell => {
            if let Some(mark) = f.hands.pop() {
                assert(mark.target() == w);
                if let Ok(call) = settle(&mut f.bits,mark,w,Ghost(n),Ghost(left),Ghost(called),Ghost(pending)) {
                    f.call = Some(call);
                }
            }
        },
        Action::Park(dest) => {
            f.destination = dest;
            f.waiting = park_at(&mut f.bed,&mut f.word,dest);
        },
        Action::Claim => {
            proof { cleared(f.bits.value,w as u64,w as u64); }
            if let Some(call) = sleep::take_asleep(&mut f.bits,w) {
                f.call = Some(call);
            }
        },
        Action::Call => {
            if let Some(call) = f.call.take() {
                if let Some(ring) = dispatch(&mut f.word,call,w,Ghost(f.waiting),Ghost(pending),
                        Ghost(requested),f.bits,Ghost(n),Ghost(left)) {
                    f.ring = Some(ring);
                }
            }
        },
        // Shutdown and independent notices need not have claimed the bit.
        Action::Notify => {
            if let Some(ring) = sleep::set_token(&mut f.word,w) {
                f.ring = Some(ring);
            }
        },
        Action::Ring => {
            if let Some(ring) = f.ring.take() {
                f.endpoint = Some(route(f.bed,ring,w,f.destination,true));
            }
        },
    }
    assert forall|i:int| 0 <= i < f.hands@.len() implies #[trigger] f.hands@[i].target() == w by {
        if i < left {
            assert(old(f).hands@[i].target() == w);
            assert(f.hands@[i] == old(f).hands@[i]);
        }
    }
    assert(window(f.bits,w,f.issued@,f.hands@.len(),f.call is Some,f.word.value == 2));
    assert(safe(f.word.value,f.waiting,f.word.value == 2,f.requested()));
    assert(f.valid(w));
    proof {
        if f.waiting && f.issued@ > 0 {
            sleeping_after_push(f.bits,w,f.issued@,f.hands@.len(),f.call is Some,f.word.value == 2,
                f.word.value,f.requested());
        }
    }
    back
}

// If take does not see the notification, the owner has already left
// the wait and a publication still has a teller or a call in flight.
fn consume(mut f:Flight,w:usize) -> (seen:bool)
    requires w < 64, f.valid(w),
    ensures seen == (f.word.value == 2), f.requested() ==> seen,
        f.issued@ > 0 && !seen ==> f.hands@.len() > 0 || f.call is Some,
{ token::take(&mut f.word) }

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

// The proof harness supplies these modules at its root.
mod moving_core {
    pub(crate) use crate::*;
}
