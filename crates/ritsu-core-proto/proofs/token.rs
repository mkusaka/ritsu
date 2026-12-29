use vstd::prelude::*;
#[path = "../src/token.rs"]
mod token;
fn main() {}

// One location in the SC order. The production alias is a shared atomic reference.
type Word<'a> = Sc;
type Bits<'a> = Mask;
verus! {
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
// enqueue and tell is responsible for executing Tell, not yet covered by it.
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
