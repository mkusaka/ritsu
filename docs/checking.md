# One specification, every check

Design of `ritsu-check`, a development crate that is not published and that no
published crate depends on outside its tests. The [state](#state) says what exists.

**Goal:** the author of a concurrent type writes its sequential behavior once. All
kinds of tests follow from that, and CI fails for a type without a specification. A
tool that someone has to remember will be forgotten.

## What the author writes

```rust
impl Spec for BoundedQueue {
    type Op = Op;      // Send(u8), Recv, Close
    type Ret = Ret;
    fn step(&mut self, op: &Op) -> Option<Ret>;   // None: this would wait
}
check!(channel, BoundedQueue, |capacity| real_channel(capacity));
```

## What follows from it

| Check | Question | Runs |
| --- | --- | --- |
| Generated sequences against the model | Is each single step right? | Every push |
| Linearizability of recorded histories | Can overlapping operations be explained by some order of single steps? | Every push, on histories from all rows below |
| Loom, small | Does every order of a few steps hold, with weak memory? | Every push |
| Shuttle, large | Do many random orders of many tasks hold? It treats atomics as sequentially consistent | Every push, longer at night |
| Deterministic simulation | Does the whole runtime hold with chosen order, time, delays and failures? | Every push, longer at night |
| Miri and ThreadSanitizer | Is memory sound on the paths that ran? | Miri on push, the other at night |
| Mutations | Do these tests notice a broken line? | At night, for changed files on push |

A failure prints a seed and one command that repeats it.

## Rules for asynchronous operations

- An operation starts at the first poll and ends when it returns ready.
- A dropped operation either took effect or did not. The checker tries both, unless
  the documentation promises that nothing happened. Then only that is accepted.
- A lost wake shows as an operation that the model allows to finish and that stays
  pending when nothing else can run.
- An order among waiting operations is part of the specification. `Spec::line` names
  the line of an operation, the free units and the rule: strict FIFO, or passed once
  at most. The checker then also orders the polls that returned pending, because
  joining a line and losing a unit happen in them. Without a line, a checker of whole
  operations cannot see an unfair order at all.
- Payloads count their drops, so that a loss or a duplicate is found without a
  special test.

## How production code takes part

One internal module supplies atomics, locks, condition variables, thread parking,
time and randomness. It re-exports the standard types in a normal build, so it costs
nothing. A cfg selects those of Loom, Shuttle or the simulation. A source check
rejects direct use of the standard ones elsewhere in concurrent code.

## Gate

A list names every public concurrent type with its specification, or with a reason
and a date why it has none. CI compares it with the public interface and fails for a
missing entry. This works like the coverage of the proofs, and the same sequential
model should later be the abstract state of the Verus contract.

## The checker

It is our own, about 350 lines after Wing and Gong with the cache of Lowe. These
crates were read first:

| Crate | Why not |
| --- | --- |
| porcupine-rs 0.3 | Has the cache, but one next state per step and a result for every operation. Nothing for a dropped, pending or blocked one |
| stateright 0.31 | Accepts unfinished operations that may have taken effect. No cache, no way to forbid an effect, no blocked operations |
| lincheck 0.2 | Finished operations only, no cache, last change in 2023 |

None knows lines. The tests compare our checker with a list of all orders on 10,000
small random histories, with every rule for drops and lines.

## State

| Step | State |
| --- | --- |
| Specification, history, checker | Done |
| Bounded channel | Open |
| Module for atomics, locks and time | Open |
| Further types, gate, nightly jobs | Open |
