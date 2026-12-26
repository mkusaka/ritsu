# Sticky cancellation

A token uses one Arc containing the sticky atomic flag and the tickets
mutex. A waiting future borrows that Arc's contents. The first AcqRel
swap to true detaches the whole map. Later callers return false. The
winner invokes callbacks after unlocking. A panicking callback cannot
stop delivery to the remaining batch before the first panic resumes.

The acquire fast path skips registration after cancellation. Otherwise
the future clones its observer before locking, checks the flag again
under the tickets lock and registers or replaces its own ticket. A
publisher that races after the recheck must wait for the lock, then
detach that registration. A publisher that has already detached the
batch synchronizes through the lock, so the recheck cannot miss it.
Dropping a waiter withdraws only its own key. Observers are destroyed
outside the lock. The flag stays set even if every waiter goes away.

The [Verus client](../crates/ritsu/proofs/cancellation.rs) expands the
[shared publish and listen branches](../crates/verus-async/src/cancellation.rs)
with SC flag operations and the runtime's B-tree mutation bodies. It
checks winner uniqueness, delayed detach, registration, replacement,
withdrawal and observer permission reclamation. For any selected key,
the finite ordered service argument assumes the detached map iterator
visits each key in order, callbacks return or unwind, and a notified
future is eventually polled. The standard B-tree implementation, mutex,
Arc, Acquire/Release refinement and OS scheduling remain trusted.

The [Loom cases](../crates/ritsu/loom/tests/cancellation.rs) exercise
the shared decisions and map actions, including two racing publishers
and a negative control that omits the recheck. The [integration tests](../crates/ritsu/tests/cancellation.rs)
cover concurrent cancellation, observer replacement, drop, reentrancy
and panic. Run them under Miri with
`cargo +nightly miri test --locked -p ritsu --test cancellation`.

## Allocation and latency

Run `cargo +stable run --release --manifest-path perf/Cargo.toml --locked --bin cancellation`.
The [raw samples](../perf/cancellation.csv) compare the embedded map, the
previous separate Event layout and a sticky flag around event-listener.
Each uses shared ownership. Creation includes destruction. Broadcast
includes creation, registering eight stack-pinned waits with no-op
wakers, cancellation and final polls. A late poll uses a cancelled token.
The table reports median per operation over ten post-warmup rounds in
one Linux x86-64 process on a shared host.

| Case | Embedded | Separate Event | event-listener |
| --- | --- | --- | --- |
| Create | 12.87 ns, 1 allocation, 96 B | 26.39 ns, 2 allocations, 112 B | 14.44 ns, 1 allocation, 32 B |
| Broadcast eight | 403.76 ns, 2 allocations, 464 B | 494.11 ns, 3 allocations, 480 B | 513.02 ns, 10 allocations, 552 B |
| Late poll | 1.35 ns, 0 allocations | 3.25 ns, 0 allocations | 3.00 ns, 0 allocations |

These timings exclude cross-thread contention and scheduler latency.
The external baseline uses less storage at creation. Observer counts
and CPU isolation should be varied before making throughput claims.
