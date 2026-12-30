# Owned file operations

`ritsu::files::Driver::new(policy, capacity)` selects one backend before it accepts any work. Use `backend()` to inspect the result and `handle()` to share admission across tasks. Set capacity to 1 through 256. Each accepted request retains a permit while queued and running, including cancelled work awaiting cleanup.

| Policy | Behavior |
| --- | --- |
| Auto | Try the native backend. Use blocking workers if setup is unsupported, not permitted or refused with ENOMEM, including unavailable builds, Linux ENOSYS and Linux before 5.6. Propagate other setup failures. |
| Native | Require the [Linux ring driver](uring.md) and the `uring` feature. Propagate setup errors. |
| Blocking | Use up to four dedicated blocking threads, capped by capacity. |
| Manual | Call `step()` to execute one request on the calling thread. This gives deterministic dispatch order for tests using real files. |

The ring needs Linux 5.6, see [the check at setup](uring.md#kernel-version). Until Linux 5.11 the memory of all rings of a user counts against RLIMIT_MEMLOCK, often 64 KiB, so ENOMEM there says that a ring is not allowed, not that memory is short.

There is no per-operation fallback. In particular a failed write may already have modified the file. Replaying that operation could duplicate its effects.

## Resource ownership

- `read_at(file, buffer, offset)` and `write_at(file, buffer, offset)` immediately attempt admission. Pass an owned regular file without append mode and an initialized vector. Use `File::try_clone()` if you need to keep a handle. The Windows fallback uses seek-based operations that can move the shared file cursor.
- Rejection returns both inputs. `WouldBlock` indicates saturation, `BrokenPipe` a closed driver, and `InvalidInput` an offset above `i64::MAX` or length above `i32::MAX`. Wait for outstanding work before retrying saturation.
- `operation.await?` returns a completion with the original vector even on syscall errors and pre-dispatch cancellation. Check `completion.result` separately. Only the first reported bytes are valid read results. Short writes and EOF are possible. Driver loss may produce an outer error without the buffer.
- `operation.cancel()` returns true only if this call prevents dispatch. A winning cancellation produces `Interrupted` when processed. Dropping the operation requests cancellation and abandons the result. Once dispatch wins the operation can still take effect.
- Call `driver.shutdown()` outside the workers to close admission, drain requests and wait for cleanup. Drop closes admission without joining workers. Dropping a manual driver discards queued work and wakes surviving receivers with an error.

## Checks

```sh
cargo +stable nextest run --locked -p ritsu --test files
RITSU_REQUIRE_URING=1 cargo +stable nextest run --locked -p ritsu --features uring --test files
verus crates/ritsu/proofs/files.rs
RITSU_FILE_ROUNDS=65536 cargo +stable run --release --locked -p ritsu --features uring --example file_pipeline
```

Run the strict second command on Linux with ring access. It rejects unavailable native setup and automatic fallback. Without the environment flag the native test tolerates EPERM, EACCES and ENOSYS.

### Before core replacement

[The prototype harness](../crates/ritsu-core-proto/tests/threads.rs) runs the same
file, filesystem, blocking pool and ring cases. The drivers are unchanged;
the shim substitutes the prototype's local executor and worker runtime.
Run the pool cases on any host and the strict command on Linux with ring access:

```sh
cargo +stable test --locked -p ritsu-core-proto --test threads
RITSU_REQUIRE_URING=1 cargo +stable test --locked -p ritsu-core-proto --features uring --test threads -- files:: uring:: fs:: pool:: shutdown_does_not a_task_gets
```

[The shutdown case](../crates/ritsu/tests/files.rs) polls a pooled write once
on a worker, then shuts down the runtime while the task holds the pending
operation or its receipt. The manual driver forces cancellation before dispatch
and retires the loan only after shutdown. Blocking and strict native drivers
can win dispatch; the test allows the write to take effect and checks that the
loan returns after driver shutdown. These races do not guarantee both orders
on a real driver. Repeat on the replacement, including the private owner tests
in the [audit rehearsal](audit-rehearsal.md).

### Pipeline and proof

The [pipeline](../crates/ritsu/examples/file_pipeline.rs) runs eight tasks over distinct 4 KiB file regions and checks every read against its task and round number. A local blocking run completed 1,048,576 operations in 7,549 ms. This includes validation and uses cached data without a durability barrier. See the [soak](soak.md) for group cancellation and cleanup checks.

The [Verus proof](../crates/ritsu/proofs/files.rs) checks executable fallback and dispatch decisions against their contracts and composes dispatch with the shared gate transition. A cancelled request cannot dispatch, a start consumes the only start opportunity, and finish reaches a terminal state. Changing automatic fallback to accept every setup error in a scratch copy failed the fallback postcondition. The proof assumes a single consumer, linearized gate updates and a truthful setup error classification. It does not verify the channel, semaphore, OS, ring implementation, completion delivery or cleanup order.

## Last-consumer teardown

The manual owner, blocking workers and local ring tasks use a shared
`Arc<Inbox<Request>>` for each queue. A surviving producer can otherwise
keep a closed channel and its unread requests alive. On loss of the last
consumer the inbox closes admission, then removes and drops each remaining
request. No queued write runs during this loss path. Normal shutdown still
drains work by executing it first.

Each accepted request owns a `Reply`. On normal completion it finishes the
gate and returns its permit before publishing the result. If the reply is
destroyed early, field order retires the gate as lost, drops the permit,
then closes the response. A subsequent cancellation attempt returns false.
Loss after submission cannot roll back external effects. Never replay a
write solely because the observer received BrokenPipe.

The [gate history](../crates/ritsu/proofs/uring.rs) covers loss before
dispatch, after cancellation or during execution. A deterministic test drops
a claimed request and the final ring inbox with queued and cancelled work,
retains a producer, and checks all three permits and replies. This simulates
owner loss without issuing a kernel request. The argument assumes reliable
channel closure, normal waker callbacks and destruction, and eventual
cleanup of any operation submitted to the kernel. A permanently blocked
worker still owns its inbox.

## Buffer delivery and reuse

Both [manual/blocking execution](../crates/ritsu/src/files.rs) and
[native execution](../crates/ritsu/src/uring.rs) call the same
[buffer transitions](../crates/ritsu/src/buffer_steps.rs). Each route owns a
vector. A cancelled or empty operation returns it directly. A read uses
its initialized length, including when capacity is larger. A successful
count greater than the returned length becomes `InvalidData`. Existing
syscall errors pass through. No failure causes a retry.

The [executable witness](../crates/ritsu/proofs/files.rs) composes the
gate decision, vector transfer, count check and actual one-shot slot
transitions. During a shutdown drain, the model handles receiver loss
before publication, after publication and normal delivery. A second take
cannot succeed. A cancelled operation can transfer its vector into a new
request. The real syscall is a boundary. The witness accepts a separate
returned vector and proves preservation from that point. It does not
prove OS read contents, allocation identity, kernel release timing, or
the Rust channel and lock machinery.

`bash scripts/buffer-control.sh` checks the witness and requires a reversed
length guard to fail the completion postcondition. Tests check addresses
and spare capacity through repeated cancellation and a short shutdown
read, plus permit recovery after a receiver abandons a blocking operation.
The [soak](soak.md) checks address stability across each write, read and
cancellation race. Address equality is runtime evidence only.

## Pool-backed positional transfers

Both file handles and the Linux ring accept `read_pooled` and
`write_pooled`. They transfer the full initialized slice, including any
padding. Inspect the returned count before using a read or resubmitting
its contents. Callers own the same lease after rejection, cancellation
before dispatch, a short operation, or a syscall error with a receipt.
The existing vector methods retain their signatures.

The private storage enum holds either the vector or the complete loan.
Only these two cases can supply a kernel pointer. Moving a request moves
the owner without relocating the allocation. A dropped receipt releases
neither the pool permit nor a kernel reference. The reaper can disconnect
the receipt and return admission credit while storage is still withheld.
A terminal CQE or a confirmed drain allows destruction. Unresolved ownership
can cost one pool slot indefinitely. Recycling clears the full allocation
before another borrower can acquire it.

The executable route and count checks in `proofs/files.rs` carry an opaque
owner identity alongside bytes, including across cancellation and delivery
loss. The syscall may change the bytes. Slice projection, private variant
matching, physical pointer identity, Drop and kernel ordering remain
trusted. Tests separately check addresses, erasure, rejections, driver
loss and a deliberately discarded real write CQE.

## Cached positional read comparison

Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin files`.
For a strict Linux ring comparison set `RITSU_REQUIRE_URING=1` and add
`--features native-files`. Each engine reads one cached 4096-byte page
per request at depth one, with a descriptor clone inside each timing.
Tokio spawn_blocking and smol unblock use the same positional syscall.
All variants keep the allocation between requests. Pool checkout and
clearing are outside the timed loop. There is one warmup round and seven
rotating rounds of 1024 samples. The [local observations](../perf/files.csv)
are medians of per-round percentiles, in microseconds.

| Engine | p50 | p95 | p99 |
| --- | ---: | ---: | ---: |
| Ritsu blocking | 20.05 | 24.72 | 55.97 |
| Ritsu blocking with loan | 20.01 | 23.76 | 51.16 |
| Tokio | 15.52 | 25.94 | 56.85 |
| smol | 19.99 | 22.04 | 43.09 |

These are shared-host observations. Worker dispatch dominates this
workload. The numbers do not measure physical disk bandwidth or ring
performance. The file system wrapper also accepts checked-out buffers
for positional transfers and preserves the sequential cursor.

### Native run at 22fbe1d2

[Strict CI](https://github.com/mkusaka/ritsu/actions/runs/51968400879/job/160677482587)
measured the six cases together. Median per-round latency in microseconds
from [42 samples](../perf/files-native.csv) follows.

| Engine | p50 | p95 | p99 |
| --- | ---: | ---: | ---: |
| Ritsu native | 20.53 | 29.22 | 33.62 |
| Ritsu native with loan | 21.27 | 25.08 | 31.86 |
| Ritsu blocking | 20.59 | 24.45 | 31.67 |
| Ritsu blocking with loan | 20.87 | 33.28 | 36.17 |
| Tokio | 21.09 | 33.94 | 37.86 |
| smol | 19.51 | 24.18 | 31.55 |

No clear advantage for a ring at depth one. Measure batching separately.

### Queue depth

Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin depth`
to measure cached waves of 8 and 32. Use the same strict flag and
feature as above for native execution. The collector pulls a full wave,
polls each child, validates bytes in input order and then reuses the
buffers. Times include collector work, descriptor duplication, dispatch
and result delivery. Each round performs 4096 operations. A wave is a
caller-side bound. Actual kernel submission batches can be smaller.

| Local backend | Depth 8 total ms | Depth 32 total ms |
| --- | ---: | ---: |
| Ritsu blocking | 25.05 | 22.07 |
| Tokio blocking | 41.26 | 41.59 |
| smol unblock | 38.06 | 32.74 |

Medians of [seven measured rounds](../perf/depth.csv) after warmup on
a shared machine. Thread pool sizes and executor policies differ. No
performance gate is derived from these measurements.

A file receipt now isolates observer panics both on successful publication
and on worker loss. The gate closes and the permit is released before
the observer runs. Manual dispatch tests include a failing first callback
and a second queued receipt during shutdown and abandonment.

### Native depth baseline

[Depth measurements](../perf/depth-native.csv) from
[CI at 15d5e00d](https://github.com/mkusaka/ritsu/actions/runs/51969937306/job/160682328243)
predate exchanging inbox queues in the ring driver.

| Engine | Depth 8 total ms | Depth 32 total ms | Depth 8 wave p99 µs | Depth 32 wave p99 µs |
| --- | ---: | ---: | ---: | ---: |
| Ritsu native | 14.87 | 11.44 | 46.27 | 110.07 |
| Ritsu blocking | 16.83 | 7.50 | 55.79 | 106.44 |
| Tokio | 29.14 | 29.93 | 96.89 | 363.36 |
| smol | 26.35 | 16.09 | 82.30 | 217.23 |

Depth 32 favored four blocking workers over a single ring driver in
this cached workload. Compare before and after on the same machine before
attributing any change to the inbox.

## Direct file I/O

`BufferPool::new_aligned(count, size, alignment)` exposes precisely size
initialized bytes at a power-of-two boundary. It reserves padding before
reading the address. Moving the loan does not resize its backing vector.
The [alignment proof](../crates/ritsu/proofs/alignment.rs) checks overflow,
offset and suffix bounds. The standard allocator and Vec address stability
within reserved capacity remain trusted. No new unsafe block is needed.

On Linux pass a file opened with O_DIRECT to the pooled positional APIs.
The caller must satisfy the device and filesystem requirements for size,
offset and alignment. An unsuitable filesystem can reject direct I/O.
There is no automatic replay. The Linux test requires an aligned 4 KiB
round trip when RITSU_REQUIRE_DIRECT is set. It checks the returned bytes
and address, without asserting how the kernel caches the request.

## Fresh and pooled reads at depth

`cargo run --release --locked --manifest-path perf/Cargo.toml --bin depth_loans`
runs cached 4 KiB positional reads at depths 8 and 32. Each wave duplicates
descriptors, acquires fresh or recycled buffers, checks selected bytes,
collects results in order and retires buffers. The pool starts full and
must return to full between waves. The instrumented system allocator
counts process-wide requests. Preallocation is excluded. Every backend
uses the same local executor. The strict Linux job adds native routes.

[Local samples](../perf/depth-loans.csv) on shared AMD EPYC 9V74 Linux,
nine visible CPUs, Rust 1.101.0. Each cell gives median total ms for
4,096 reads and median wave p99 µs over seven rounds after warmup.

| Route | Depth 8 | Depth 32 |
| --- | ---: | ---: |
| Ritsu blocking, fresh | 25.50 / 120 | 19.21 / 275 |
| Ritsu blocking, pooled | 24.07 / 86 | 20.47 / 265 |
| Smol unblock | 29.97 / 111 | 23.73 / 381 |
| Tokio spawn_blocking | 42.07 / 180 | 43.47 / 794 |

Reusing the pool removed one allocation and 4,096 requested bytes per
read. Total time increased at depth 32 on this host. Keep both ownership
paths available. Compare only within this benchmark, since other depth
runs reuse vectors across waves without an instrumented allocator.

[Strict Linux comparison](https://github.com/mkusaka/ritsu/actions/runs/51976270258/job/160702230357)
at aa9fae14 ran the same instrumented workload on a GitHub Ubuntu 24.04
runner. [All 84 samples](../perf/depth-loans-native.csv) use the units
and warmup above. The native driver was required. The runner is shared.

| Route | Depth 8 | Depth 32 |
| --- | ---: | ---: |
| Native fresh | 14.63 / 42 | 7.29 / 77 |
| Native pooled | 14.69 / 41 | 7.86 / 82 |
| Blocking fresh | 14.19 / 51 | 11.29 / 127 |
| Blocking pooled | 14.12 / 48 | 7.64 / 100 |
| Smol unblock | 20.12 / 67 | 12.49 / 167 |
| Tokio spawn_blocking | 22.64 / 75 | 19.94 / 201 |

Pooling saved 16 MiB of requested bytes per 4,096 reads on the native
path. At depth 32 it increased median total time by about 8 percent.
Keep pooling explicit. These cached reads provide no evidence of durable
write throughput or cold device performance.

The two runs at depth 32 disagree on whether the ring beats blocking threads, and
nobody has resolved it. See the [decision](decisions/0025-io-uring.md).

### Adopting a configured ring

With Linux uring enabled, `files::Driver::from_native` takes ownership
of an existing `uring::Driver`. This preserves its capacity, recovery
monitor, wait policy and any operations already admitted. Cloned native
handles and new file handles use the same owner. Closing the common
driver also closes admission for the older handles. No fallback or
operation replay takes place.

### Repeat on d80c1787

The [required native run](https://github.com/mkusaka/ritsu/actions/runs/51997253884/job/160768922829)
used the same 4 KiB cached workload on shared GitHub Ubuntu 24.04,
stable Rust 1.101.0. Each cell shows median time for 4,096 reads
in milliseconds and median wave p99 in microseconds across seven
measured rounds. The [84 samples](../perf/depth-loans-d80c1787.csv)
also record requested bytes and allocations.

| Route | Depth 8 | Depth 32 |
| --- | ---: | ---: |
| Native fresh | 11.82 / 32.46 | 7.44 / 88.43 |
| Native pooled | 12.13 / 34.41 | 7.47 / 79.47 |
| Blocking fresh | 11.43 / 35.14 | 6.94 / 92.56 |
| Blocking pooled | 11.17 / 36.18 | 5.81 / 83.21 |
| Smol unblock | 16.36 / 57.10 | 11.22 / 176.97 |
| Tokio spawn_blocking | 20.46 / 71.92 | 23.28 / 408.46 |

At depth 32 native pooling saved 4,096 allocations and 16 MiB per
round with nearly unchanged total time. Blocking pooled had the
lowest median total time at both depths. Preserve explicit backend
and pool selection. The host was shared and these measurements do
not isolate device latency, cold starts or cancellation cost.

The two runs at depth 32 disagree on whether the ring beats blocking threads, and
nobody has resolved it. See the [decision](decisions/0025-io-uring.md).

### Closing admission without blocking a runtime worker

Use `driver.drain().await` for blocking and native owners, or wrap
that future in `ritsu::time::timeout` to limit caller waiting. The first
poll closes admission. Dropping a pending wait does not reopen it or
discard accepted work. A later wait can resume observation. Native
owners wait for reported recovery too. Manual drivers return Unsupported
and keep accepting work so the caller can still step the queue. A
worker cannot drain its own service.

The blocking driver registers one completion right per worker. Each
worker drops its inbox reference before reporting exit. Unwind marks
failure before counting down. The last decrement wakes the waiters.
The [worker client](../crates/ritsu/proofs/file_workers.rs) checks
that result given one distinct right per worker and the receiver
drop order. Loom checks failure visibility at the zero transition.
Thread joins remain the responsibility of shutdown.

The [permit history](blocking-proof.md#permit-histories) distinguishes a
blocking file reply from a shared worker queue place. Cancelling before
start or abandoning a receipt does not itself refund a file permit. The
request returns it on completion or destruction, even during shutdown.
This is admission credit, not a native buffer reclamation witness.
