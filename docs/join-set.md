# JoinSet completion queue

The set is in [children.rs](../crates/ritsu/src/runtime/children.rs), its queue in [ready.rs](../crates/ritsu/src/runtime/ready.rs). They work
with any kind of handle, because the prototype of the task core uses them too. Their
[specification](../crates/ritsu-check/tests/futures.rs) is `ready`.

Each successful submission inserts a handle in a generational arena and
publishes its key once to the set's FIFO. The first probe either consumes
the completed result or stores a typed completion observer directly in
the child's reply slot. The observer contains the key and a shared queue
reference. Finishing removes it under the reply lock, then publishes
the same key once outside that lock. Every pending child therefore needs
at most one more probe. An ordinary RemoteTask still stores a Waker.
Neither observer type requires a separate callback allocation.

A waiting parent has one registration in the set. A fast pop avoids
cloning a waker on a nonempty queue. On a miss the parent clones its
waker, then checks the queue again and registers under one lock. Dropping
the wait removes that registration and leaves child cancellation rights
intact. Yield points precede key removal. Once a key is detached, there
is no suspension until its result is consumed or its observer installed.
Dropping the set withdraws every child. Abort-all visits occupied arena
values, scanning up to the historical slot count.

The [Verus client](../crates/verus-async/proofs/completion_queue.rs)
checks the same publish, take, select, finish and observe operations.
Both early and late completion deliver a single result. The proof handles
abandoning or replacing the parent and publishing during the fast-pop
miss. A FIFO rank decreases despite later appends, assuming repeated
service. The proof covers a single key and serialized actions. The
correspondence to an arena allocation, mutex exclusivity, callback
execution and executor fairness remain assumptions.

Run the [Loom suite](../crates/ritsu/loom/tests/join_set.rs) and the
[worker tests](../crates/ritsu/tests/join_set.rs). The latter run with and without
stealing and include repeated key reuse,
shutdown, parent replacement and budget exhaustion.

## Comparison with scanning

The release binaries join_repoll and join_set in perf run against a
single worker. The samples used an earlier worker that has been removed. Medians exclude warmup round zero. The
[spurious poll sample](../perf/join-repoll.csv) polls each waiting set
512 times per round after the initial probe. The scan checks every
pending handle in an arena. The FIFO checks the parent registration.

| Pending children | Scan per poll | FIFO per poll |
| ---: | ---: | ---: |
| 32 | 242 ns | 7.9 ns |
| 256 | 2,253 ns | 8.2 ns |
| 1,024 | 9,564 ns | 8.4 ns |

The [paired sample](../perf/join-set.csv) alternates the former scan
and current FIFO over eight post-warmup rounds. It builds the sets
before timing. Draining 1,024 completed children took median 52.2 µs
for the scan and 50.5 µs for the FIFO. Sequentially aborting one child
and waiting for cleanup before aborting the next took 13.0 ms and
14.7 ms respectively. Both measured windows allocated zero times.
The latter case includes a worker round trip per child. Retest that
latency with isolated workers before making broader speed claims.
