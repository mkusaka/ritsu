//! Production mark transitions at their single SeqCst linearization points.
#![feature(proc_macro_hygiene)]
use verus_state_machines_macros::tokenized_state_machine;
use vstd::prelude::*;
#[path = "../../ritsu/src/core/mark_steps.rs"]
mod mark_steps;
use mark_steps::*;
fn main() {}

verus! {
struct Counter { value: usize }
struct Mask { value: u64 }
type Count<'a> = Counter;
type Bits<'a> = Mask;
enum Order { SeqCst }
use Order::SeqCst;

impl Counter {
    fn compare_exchange(&mut self, expected: usize, next: usize, _: Order, _: Order) -> (r: Result<usize, usize>)
        ensures if old(self).value == expected {
            r == Ok(expected) && final(self).value == next
        } else {
            r == Err(old(self).value) && final(self).value == old(self).value
        },
    {
        let seen = self.value;
        if seen == expected {
            self.value = next;
            Ok(seen)
        } else {
            Err(seen)
        }
    }

    fn swap(&mut self, value: usize, _: Order) -> (prior: usize)
        ensures prior == old(self).value, final(self).value == value,
    {
        let prior = self.value;
        self.value = value;
        prior
    }

    fn store(&mut self, value: usize, order: Order)
        ensures final(self).value == value,
    {
        let _ = self.swap(value, order);
    }

    fn fetch_add(&mut self, n: usize, order: Order)
        ensures final(self).value == if old(self).value + n > usize::MAX {
            old(self).value + n - usize::MAX - 1
        } else { old(self).value + n },
    {
        let left = usize::MAX - self.value;
        let next = if n > left { n - left - 1 } else { self.value + n };
        let _ = self.swap(next, order);
    }

    fn fetch_sub(&mut self, n: usize, order: Order)
        ensures final(self).value == if old(self).value < n {
            usize::MAX - (n - old(self).value) + 1
        } else { old(self).value - n },
    {
        let next = if self.value < n { usize::MAX - (n - self.value) + 1 } else { self.value - n };
        let _ = self.swap(next, order);
    }
}

impl Mask {
    fn fetch_or(&mut self, mask: u64, _: Order)
        ensures final(self).value == old(self).value | mask,
    {
        self.value |= mask;
    }

    fn fetch_and(&mut self, mask: u64, _: Order)
        ensures final(self).value == old(self).value & mask,
    {
        self.value &= mask;
    }
}

// The word's custodian keeps the authoritative shard. A successful claimant
// gets the only release right. This is the proof interface; production
// caller order is checked separately by the duty proof.
tokenized_state_machine! { ownership {
    fields {
        #[sharding(variable)]
        pub code: usize,
        #[sharding(option)]
        pub right: Option<usize>,
    }
    #[invariant]
    pub fn agrees(&self) -> bool {
        if self.code == 0 { self.right is None } else { self.right == Some(self.code) }
    }
    init! {
        empty() { init code = 0; init right = None; }
    }
    transition! {
        acquire(code: usize) {
            require pre.code == 0 && code != 0;
            update code = code;
            add right += Some(code);
        }
    }
    transition! {
        release(code: usize) {
            remove right -= Some(code);
            assert pre.code == code && code != 0;
            update code = 0;
        }
    }
    #[inductive(empty)]
    fn empty_inv(post: Self) {}
    #[inductive(acquire)]
    fn acquire_inv(pre: Self, post: Self, code: usize) {}
    #[inductive(release)]
    fn release_inv(pre: Self, post: Self, code: usize) {}
}}

fn claim(word: &mut Counter, worker: usize, Tracked(instance): Tracked<&ownership::Instance>,
         Tracked(code): Tracked<&mut ownership::code>) -> (receipt: Tracked<Option<ownership::right>>)
    requires worker < 64, old(code).instance_id() == instance.id(), old(code).value() == old(word).value,
    ensures final(code).value() == final(word).value, final(code).instance_id() == instance.id(),
        receipt@.is_some() == (old(word).value == 0),
        receipt@ is Some ==> receipt@->0.instance_id() == instance.id()
            && receipt@->0.value() == worker + 1,
        old(word).value != 0 ==> final(word).value == old(word).value,
{
    let won = mark_claim(word, worker);
    let tracked receipt = if won {
        Some(instance.acquire((worker + 1) as usize, code))
    } else {
        None
    };
    Tracked(receipt)
}

fn release(word: &mut Counter, Tracked(instance): Tracked<&ownership::Instance>,
           Tracked(code): Tracked<&mut ownership::code>, Tracked(receipt): Tracked<ownership::right>)
    requires old(code).instance_id() == instance.id(), old(code).value() == old(word).value,
        receipt.instance_id() == instance.id(),
    ensures final(word).value == 0, final(code).value() == 0,
        final(code).instance_id() == instance.id(),
{
    proof { instance.release(receipt.value(), code, receipt); }
    mark_clear(word);
}

fn clear_bit(bits: &mut Mask, worker: usize, other: usize)
    requires worker < 64, other < 64, worker != other,
    ensures final(bits).value & (1u64 << worker) == 0,
        final(bits).value & (1u64 << other) == old(bits).value & (1u64 << other),
{
    let ghost was = bits.value;
    mark_clear_bit(bits, worker);
    proof {
        let i = worker as u64;
        let j = other as u64;
        assert((was & !(1u64 << i)) & (1u64 << i) == 0) by(bit_vector);
        assert((was & !(1u64 << i)) & (1u64 << j) == was & (1u64 << j)) by(bit_vector)
            requires i < 64, j < 64, i != j;
    }
}

fn set_bit(bits: &mut Mask, worker: usize, other: usize)
    requires worker < 64, other < 64, worker != other,
    ensures final(bits).value & (1u64 << worker) != 0,
        final(bits).value & (1u64 << other) == old(bits).value & (1u64 << other),
{
    let ghost was = bits.value;
    mark_set_bit(bits, worker);
    proof {
        let i = worker as u64;
        let j = other as u64;
        assert((was | (1u64 << i)) & (1u64 << i) != 0) by(bit_vector) requires i < 64;
        assert((was | (1u64 << i)) & (1u64 << j) == was & (1u64 << j)) by(bit_vector)
            requires i < 64, j < 64, i != j;
    }
}
}
