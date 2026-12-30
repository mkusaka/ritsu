//! Potential method for finite prefixes. A client supplies projections, not
//! a balance history or a separate (and potentially forged) list of deposits.
use vstd::prelude::*;

verus! {
pub enum Event { Other, Find, Elapsed(nat) }

#[verifier::reject_recursive_types(S)]
#[verifier::reject_recursive_types(E)]
pub struct Meter<S, E> {
    pub per_find: nat,
    pub per_tick: nat,
    pub burst: nat,
    pub left: spec_fn(S) -> nat,
    pub work: spec_fn(S, E) -> nat,
    pub event: spec_fn(S, E) -> Event,
}

pub struct Total { pub work: nat, pub finds: nat, pub time: nat }

impl<S, E> Meter<S, E> {
    pub open spec fn charge(self, s: S, e: E) -> Total {
        let event = (self.event)(s,e);
        Total { work: (self.work)(s,e), finds: if event is Find { 1 } else { 0 },
            time: match event { Event::Elapsed(n) => n, _ => 0 } }
    }

    pub open spec fn income(self, t: Total) -> nat {
        self.per_find * t.finds + self.per_tick * t.time
    }

    pub open spec fn step(self, s: S, e: E, next: S) -> bool {
        let cost = self.charge(s,e);
        (self.left)(next) + cost.work <= (self.left)(s) + self.income(cost)
    }

    pub open spec fn total(self, states: Seq<S>, events: Seq<E>, n: nat) -> Total
        recommends n <= events.len(), n < states.len(),
        decreases n,
    {
        if n == 0 { Total { work: 0, finds: 0, time: 0 } } else {
            let a = self.total(states,events,(n-1) as nat);
            let b = self.charge(states[n-1],events[n-1]);
            Total { work: a.work + b.work, finds: a.finds + b.finds, time: a.time + b.time }
        }
    }

    pub proof fn bound(self, states: Seq<S>, events: Seq<E>, n: nat)
        requires states.len() == events.len()+1, n <= events.len(),
            (self.left)(states[0]) <= self.burst,
            forall|i:int| 0 <= i < n ==> self.step(states[i], #[trigger] events[i], states[i+1]),
        ensures ({ let t = self.total(states,events,n);
            t.work + (self.left)(states[n as int]) <= self.income(t) + self.burst }),
        decreases n,
    {
        if n > 0 {
            self.bound(states,events,(n-1) as nat);
            let a = self.total(states,events,(n-1) as nat);
            let b = self.charge(states[n-1],events[n-1]);
            assert(self.step(states[n-1],events[n-1],states[n as int]));
            assert(self.income(self.total(states,events,n)) == self.income(a) + self.income(b)) by {
                vstd::arithmetic::mul::lemma_mul_is_distributive_add(self.per_find as int,a.finds as int,b.finds as int);
                vstd::arithmetic::mul::lemma_mul_is_distributive_add(self.per_tick as int,a.time as int,b.time as int);
            }
        }
    }
}
}
