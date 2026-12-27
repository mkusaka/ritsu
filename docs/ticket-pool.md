# Ticket workers with work stealing

On targets with 64-bit atomics, opt in through the builder.

```rust
use ritsu::{runtime::ExperimentalBackend, LocalExecutor, Runtime};

let pool = Runtime::builder()
    .workers(4)
    .capacity(64)
    .work_stealing(true)
    .experimental_backend(ExperimentalBackend::Ticket)
    .build()
    .unwrap();
let task = pool.spawner().spawn_preferred(0, async { 42 }).unwrap();
assert_eq!(LocalExecutor::new().run_until(task), Ok(42));
pool.shutdown();
```

## Ownership and wake path

1. The [existing submission layer](runtime.md) reserves one live slot
   in a bounded inbox. Each worker allocates ticket slots in
   blocks of 56 up to that number.
   Both worker count and capacity must be positive. The active task limit
   per pool is their product. Submission can reject a full inbox.
2. A worker claims one local job or steals an unstarted movable job under
   the [paired inbox locks](stealing.md). The reservation moves before
   the first poll. A job submitted with `spawn_on` cannot move.
3. The destination hands the existing pinned job box to its private
   [ticket executor](ticket-executor.md) and consumes at most one ticket
   before the next requested admission scan. Remote wakes publish to
   this owner even when the source becomes idle. No started job moves.
4. Admissions, capacity returns and closure request a rescan through an
   atomic flag. A notification sets the flag before unparking the worker.
   A ticket publisher unparks the same thread after enqueueing. Every
   successful tick returns to the top of the loop before another park.
5. A terminal poll can release a logical reservation before its last
   stale wake drains. A worker without physical space registers for
   closure but leaves jobs in the inbox. Draining a ticket that restores
   space requests a fresh scan, including when the logical release has
   already been observed.
6. Shutdown closes admission, wakes workers and discards unfinished
   work. Already running polls may finish. Pending payloads drop on
   their owner. The usual remote handle, group and panic policy applies.

The lock-free claim covers ticket publication and consumption with native
lock-free 64-bit atomics. Admission, reservation transfer, cancellation
channels, results, parking and allocation have no such guarantee. No
global FIFO is promised. A delayed publisher may delay reuse of one
slot. Progress assumes eventual publication, scheduling and terminating
polls. Memory and sparse queue scans scale with configured capacity.

## Checks

```sh
cargo +stable nextest run --locked -p ritsu --test ticket_pool --test worker_cleanup --test runtime
cargo +stable nextest run --locked --manifest-path crates/ritsu/loom/Cargo.toml --test ticket_pool
```

[Integration tests](../crates/ritsu/tests/ticket_pool.rs) force a transfer
with a blocked source, race remote wakes, check owner-side destruction,
exercise a saturated thief and one-slot recycling, and join 256 children
across four workers. The [Loom check](../crates/ritsu/loom/tests/ticket_pool.rs)
uses the production rescan latch and ticket FIFO with two publishers and
one park token. It abstracts admission as one wake. The transfer and
ticket proofs do not verify the entire multi-worker loop or OS parking.

## Matched skew probe

`cargo +stable run --release --locked -p ritsu --example steal -- --tickets`
compares the two stealing backends on targets with 64-bit atomics. Two
workers with 256 slots each receive 256 CPU tasks preferring worker zero.
Each sample measures submission through join. The probe checks matching
checksums, discards one warmup pair and alternates order for ten pairs.

On a shared Linux x86_64 AMD EPYC 9V74 host with rustc 1.101.0, median
elapsed times were 2.114 ms for regular stealing and 2.195 ms for ticket
workers. The ticket median was 3.8% slower. The ranges overlap. This
workload contains no repeated remote wake traffic and cannot establish a
general performance advantage. Keep the new backend opt-in.

```csv
sample,stealing_ns,tickets_ns
1,2105782,2192353
2,2075617,2283800
3,2104050,2092683
4,2070550,2360465
5,2168497,2197550
6,2120554,2272364
7,2172232,2312774
8,2133964,2160425
9,2107616,2072642
10,2122187,2073083
```
