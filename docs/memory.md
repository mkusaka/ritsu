# Memory verification experiments

The production baseline uses a mutex. Its [contract](../crates/verus-memory/README.md)
and [conservation proof](../crates/verus-memory/proofs/publication.rs) concern
single-use publication. The two-location experiment below investigates one
possible future implementation technique. It does not change the runtime.

## Loom

Run `bash scripts/memory.sh` with stable Rust, rustfmt, Clippy and nextest.
The isolated [Loom workspace](../crates/verus-memory/loom) pins dependencies
in its own lockfile and compiles the actual slot source against Loom's Arc
and Mutex. It checks publish versus take, two concurrent takes, and close
versus publish with a counted destructor. This covers small executions
under Loom's model and leaves the behavior of std synchronization trusted.

Two additional tests share a message-passing scenario. The writer stores 42
to an initially zero atomic payload with Relaxed ordering and sets a flag
with Release. The reader tests the flag before joining the writer and loads
the payload with Relaxed ordering only when the flag is true. Acquire on the
flag must prevent a stale zero. Changing only the flag load to Relaxed must
expose a stale read in Loom. The negative test matches that specific panic.

## Optional iRC11 run

Use a separate checkout of [Verus at d2b273e](https://github.com/verus-lang/verus/tree/d2b273e8d5831a607c144597d57e885f8050d34a).
The stock verifier used by `scripts/check.sh` lacks `vstd::atomic_weak`.
Follow the checkout's build prerequisites and use its Rust toolchain.
From the Ritsu root, with `IRC11_DIR` pointing to the checkout, run

```bash
(
  cd "$IRC11_DIR/source"
  ./tools/get-z3.sh
  source ../tools/activate
  vargo build --vstd-weak-memory
)
IRC11_VERUS="$IRC11_DIR/source/target-verus/debug/verus" bash scripts/memory.sh
```

The [lemma](../crates/verus-memory/irc11/message_passing.rs) takes vstd's
store and load relations as premises. It assumes the data store has the
maximum timestamp and the flag load reads the specified release message.
Release carries the writer's view. Acquire includes that view in the reader's
current view, so timestamp monotonicity rules out every earlier data write.
The control switches the flag read to Relaxed and requires verification to
fail on the payload postcondition. Proof failure alone supplies no execution
witness. Loom supplies an independent stale-read example.

This experiment trusts the branch's view axioms, history model and external
atomic specifications. It does not construct permissions for Rust threads,
establish the premises from runtime code, verify the compiler mapping to
hardware, or justify replacing the mutex. A future optimization needs a
refinement proof for ownership, abandonment and destruction as well.
