# Bounded filesystem service

`ritsu::fs::FileSystem::new(workers, capacity)` allocates a fixed blocking
pool. `FileSystem::shared()` uses separate [process-wide
pools](runtime.md#shared-blocking-pool) for files and resolution. Neither can
be drained. Private instances keep both operations on their own fixed pool.
Keep the service alive while borrowed File handles exist. Shutdown
drains admitted work and joins the pool outside the executor. The queue
limit excludes currently executing workers. Operations wait for room in
the queue. Dropping one that is still waiting prevents it. A closed
service, a worker panic or a lost reply yields BrokenPipe. Once
submitted, dropping the observer does not retract the operation or undo
side effects.

- Use open for reading, create for read/write with truncation and
  open_with for custom standard OpenOptions. Whole-file read/write,
  metadata, read_dir, create_dir_all, copy, rename, remove_file and
  empty-directory removal run on this pool. read_dir materializes the
  directory contents. Whole-file reads can also allocate arbitrarily.
- File implements the common AsyncRead, AsyncWrite and fs::AsyncSeek.
  Borrowed reads and writes stage at most 64 KiB per operation. Vectored
  operations transfer owned vectors and can produce a short result.
  Inspect the returned count. write_all consumes a complete Vec.
- The single cursor permit moves into the admitted closure. Cancellation
  cannot let a later cursor operation overtake it. The closure drops its
  handle and releases the permit before publishing a result. Explicit
  close waits for earlier cursor operations and consumes this handle.
  Closing does not imply durable storage. Use sync_data or sync_all when
  durability is required. A cancelled close still drops the handle.
- read_at and write_at duplicate the descriptor synchronously and submit
  to a caller-selected [file driver](files.md). Use Policy::Auto for
  native setup with blocking fallback. Admission failure returns the
  input buffer. Submitted position-independent operations can outlive
  this handle and run concurrently with cursor operations. Do not use
  append mode for positioned writes or race conflicting operations.
- `resolve` runs the platform resolver on the shared resolver pool or the
  instance's private pool. Its 30 s system-clock deadline includes admission;
  it cannot interrupt a lookup that has already started. A slow lookup can
  continue occupying its worker after the caller times out.

The [integration tests](../crates/ritsu/tests/fs.rs) cover path lifecycle,
failed lookups, vector transfer, positional saturation and cursor isolation.
A module test holds an admitted operation across observer cancellation,
then checks the cursor credit and waiting on a full queue. The semaphore
credit proof and file driver transition proofs cover constituent steps.
There is no proof of filesystem semantics, resource lifetime through
arbitrary worker panics, ordering under conflicting callers, or progress
of blocking system calls. The platform filesystem, resolver, pool,
descriptor duplication and cancellation delivery remain trusted.
Direct I/O with aligned storage, comparative throughput and broader
filesystem Loom exploration remain open.

## Cursor and timer evidence

The [cursor and timer witness](../crates/ritsu/proofs/file_cursor.rs)
checks the production 64 KiB stage bound, acceptance of short transfers,
timer generation and withdrawal. It assumes valid initialized OS read
counts and correct invocation. The [Loom test](../crates/ritsu/loom/tests/file_cursor.rs)
uses the production cursor lease with atomic mock resources. A later holder
can observe availability only after descriptor release. A negative control
publishes availability from cancellation before the worker finishes. The
model abstracts permit acquisition and worker delivery. The timer tests
also check cancellation and reset of 256 outstanding registrations.

The [byte-stream test](../crates/ritsu/tests/byte_stream.rs) writes a
131,079-byte file through an owned positional submission and transfers it
through a generic pooled copier from file to TCP and TCP to file. It
checks the returned allocation address, EOF, half-close, restored pool
capacity and the entire destination. Require a ring on supported Linux
with `RITSU_REQUIRE_URING=1 cargo +stable nextest run --locked -p ritsu --features uring --test byte_stream`.
Without that flag the setup policy is automatic.

## Owned cursor buffers

`read_owned` and `write_owned` wait for queue capacity using
`Pool::submit_wait`. A pending submission owns the closure and the
cursor lease. Dropping that future before admission releases both.
After admission, the worker keeps them even if the observer leaves.
The outer error reports dispatch or lost response and carries no loan.
A completed syscall returns the original vector and an inner result,
including short counts, EOF and OS errors. Use only the reported read
prefix. These operations accept the full initialized vector. They have
no implicit 64 KiB staging limit.

[The client](../crates/ritsu/proofs/support/owned_cursor.rs) checks the production
count validation and reply transfer using a tracked pointer for an arbitrary
post-syscall vector. It follows the owner through a delivered or abandoned
reply. Syscall behavior, cursor ordering in the filesystem, queue fairness
and automatic destruction remain external. Loom checks worker release
before reply observation and the overlap mutation. The saturation test
checks withdrawal before admission.

### Matched cursor comparison

Run `cargo run --release --locked --manifest-path perf/Cargo.toml --bin cursor`.
On shared Linux AMD EPYC 9V74 with nine visible CPUs and Rust 1.101.0,
one warmup and seven measured rounds rotated through the same local
executor and cached file. Each round checked 256 cycles of seek, 4 KiB
read, seek, 4 KiB write and flush. No durable sync was requested.
[Raw measurements](../perf/cursor.csv) include process-wide allocation
requests. Values below are medians across rounds.

| API | p50 µs | p99 µs | Allocations/cycle | Requested bytes/cycle |
| --- | ---: | ---: | ---: | ---: |
| Ritsu borrowed | 101.68 | 236.33 | 12 | 8,664 |
| Ritsu owned | 99.18 | 198.36 | 10 | 560 |
| Smol | 138.99 | 381.22 | 10 | 16,777,960 |

Smol's blocking adapter requests large pipe buffers when switching
directions. Requested bytes measure allocation traffic, not physical
memory use. This seek-heavy workload does not characterize sequential
streaming. Retain borrowed calls for convenience and prefer owned
buffers for repeated operations with reusable storage.

### Progress after cursor acquisition

[Cursor service](../crates/verus-async/temporal/cursor.rs) starts after a
serial permit is acquired. Its rank is queue capacity plus two during
admission, FIFO position plus two for an accepted request, one while
executing and zero at disposition. Full retries stutter. Admission,
dispatch of a predecessor, rejection on shutdown and reply settlement
decrease the rank. The argument requires eventual admission or closure,
worker service, terminating system calls and eventual reply disposition.
It cannot rule out indefinite barging or a hung filesystem.

The executable witness places descriptor, permit and buffer identities
in the real FIFO operations. It transfers the complete preceding sequence
to peers before dispatch. It models bytes at syscall return, consumes
two distinct permissions in the order of the explicit drops, then
publishes or discards the original allocation. Reversing the drops fails
verification. Mapping the tracked identities to Arc, Semaphore, Vec and
the boxed closure is trusted. The unwind path relies on Rust field order.

### Serial acquisition and cancellation

The [serial witness](../crates/verus-async/temporal/serial.rs)
starts with one free permit. An earlier holder consumes it. A cursor
and its successor register, and the first release selects the cursor.
The selected permit identity enters the queued loan. A competing poll
must still fail during service. After ordered release the next user
takes the grant and eventually restores the single credit. The same
witness covers a discarded result.

For an arbitrary registered target, the temporal rank adds a poll
and the number of pending predecessors plus selection to the admission
bound. Cancellation of a peer cannot increase the rank. Dropping a
selected predecessor forwards service. This progress argument assumes
the target remains live, fair releases, callback delivery and repoll.
The [runtime test](../crates/ritsu/src/fs.rs) removes both a queued and
a selected predecessor and checks the original destination and read
offset. The argument does not verify file contents or CPU scheduling.

### Positional duplicates across close

[Descriptor ownership](../crates/ritsu/proofs/position.rs) checks the
shared pairing of a clone result with a loan. An unsuccessful clone
returns that loan. A rejection or normal completion releases the
duplicate before returning the loan. Two independent duplicate rights
can outlive the cursor and its serial permit, with either completion
order. The worker handling explicit close now owns the serial permit
through the ordered release even when the caller cancels after admission.

The [manual driver test](../crates/ritsu/tests/fs.rs) closes the cursor
before servicing two reads and collects the replies in reverse order.
It checks allocation identities, initialized prefixes and pool counts.
A single read may be short. Descriptor duplication, actual file contents,
drop behavior and OS offset isolation are assumptions. This argument
does not establish ordering for conflicting writes.

### Blocking pool setup

The blocking group embeds the same latch state used by CountdownLatch
inside the shared worker group. Completion futures borrow its mutex.
The observer queue, last-worker wake and failure publication rules are
unchanged. There is no additional reference count for the latch.

Run cargo run --release --locked --manifest-path perf/Cargo.toml --bin
file_start (one line). Counts span construction through joining all
workers, with one warmup per size. In a local matched release build
each of 100 samples gave the following allocation totals.

| Workers | Nested latch | Embedded latch |
| --- | --- | --- |
| 1 | 14 calls, 770 bytes | 13 calls, 754 bytes |
| 4 | 29 calls, 1256 bytes | 28 calls, 1240 bytes |

Thread scheduling on a shared host dominates the time column. These
measurements establish an allocation difference only.

### Asynchronous worker shutdown

FileSystem::drain and blocking::Pool::drain seal admission on the first
external poll. Accepted closures finish before worker exit. A blocked
submit_wait retains its closure until its next poll or cancellation,
then observes closure or drops the pending job. A panicking sender
notification cannot prevent other observers from seeing closure.
A timed-out drain can be resumed. The last worker publishes failure
before decrementing the shared latch. A job panic caught by the pool
only closes that job's reply. A worker unwinding out of its loop
sets the group error. Use shutdown for thread joins.

Calling drain on a worker returns WouldBlock. The check repeats after
migration. On the filesystem, cursor work goes through the closed pool
and independent positional requests still use their own driver. Closing
admission never rolls back a running syscall. Threads and OS calls need
to make progress for the latch to reach zero.

### Cold one-job comparison

The [benchmark](../perf/src/bin/pool_shutdown.rs) rotates three paths
for one warmup and 100 measured samples per backend. A shared Ritsu
local executor waits for the result. Each sample constructs a fresh
pool or current-thread runtime with one blocking worker allowed,
submits one integer operation, receives its value and joins or drops
the backend. The extra drain precedes joining. Tokio includes runtime
construction and lazy worker creation. The scopes differ, so these
[raw samples](../perf/pool-shutdown.csv) describe end-to-end cost only.

| Path | p50 ns | p95 ns | p99 ns | Median allocations | Median bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ritsu join | 15763 | 122524 | 255285 | 13 | 758 |
| Ritsu drain and join | 18107 | 108153 | 162114 | 14 | 1126 |
| Tokio drop | 19409 | 113881 | 233381 | 17 | 3163 |

The shared Linux host reported AMD EPYC 9V74, Rust 1.101.0 and
Tokio 1.55.0. Build the release pool_shutdown binary under perf with
the lockfile, then run it with taskset -c 6,7. Timing uses nearest
ranks. The tails are noisy. Keep drain explicit and repeat on isolated
hardware before making performance claims.

The [cursor proof](../crates/ritsu/proofs/support/owned_cursor.rs) also expands
the actual lease method. On normal return the operation observes the file
operand, the file permission is consumed before the permit permission,
and the caller receives the same output. Passing the permit operand
to the operation fails its precondition. The unwind path still depends
on Rust field destruction order and the filesystem driver.

### Vectored cursor ownership

read_vectored_owned and write_vectored_owned submit one serialized
blocking operation. They retain the outer vector and its inner allocations
and return both the buffers and the syscall result. A successful count
is a prefix across the vectors. A short result does not retry. The
existing read_vectored and write_vectored interfaces keep their original
result types. An outer error still means no reply, including worker loss.
Dropping an admitted request relinquishes the reply and cannot undo I/O.

The worker checks the aggregate length before constructing views, rejects
oversized Windows entries and applies finish_cursor to the complete owner.
The [vector reply client](../crates/ritsu/proofs/support/owned_cursor.rs) checks
the production vector_extent loop against the mathematical byte total
and per-segment bound. It instantiates the result check with this total
and follows the entire vector through one reply or abandonment. A
negative control accepts an oversized successful count. View construction,
the platform syscall and the actual descriptor remain trusted.
