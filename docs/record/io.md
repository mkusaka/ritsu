# I/O and cancellation

The original native readiness registration and placement results on this page concern the fixed core. See [I/O](../io.md) for the switch rehearsal.

Use `ritsu::io::TcpListener` and `TcpStream` for nonblocking TCP. Ritsu drives Linux readiness through epoll and owns its monotonic timers. macOS uses kqueue. Remaining targets use async-io for descriptor readiness. A readiness event permits another syscall attempt. It does not transfer buffer ownership to a background driver. A cancelled write may have sent a prefix. Timeout checks the operation first and drops it on expiration.

For regular files, submit owned work to `blocking::Pool`. A full queue rejects immediately. Dropping a result discards the output, including a late file read. Running synchronous operations continue. Explicit shutdown drains and joins workers from outside the pool. Dropping the pool closes admission and lets the threads exit after draining. Avoid waiting synchronously on the same pool from its workers.

The simulator is independent of the OS. `sim::Clock` wakes timers in deadline and registration order when advanced. `internal::Driver` gives every prepared request a process-unique ID. Cancel before submission returns the buffer immediately. Cancel after submission records intent and retains the buffer until completion. Completion wins against a later cancel. Duplicate and stale IDs have no effect. Destroying a simulated driver represents quiescence. A real completion backend must obtain that guarantee from the kernel.

## UDP and local sockets

Use `UdpSocket::bind` with a socket address and pass one buffer per packet to
`recv_from` or `send_to`. Zero bytes are a valid UDP message. A short receive
buffer can truncate a datagram. On Unix, `UnixStream::pair` provides an
unnamed connected pair. Use `UnixListener::bind` and `UnixStream::connect`
for filesystem endpoints. The caller is responsible for removing the socket
path. Stream reads and writes may transfer a prefix.

## Backpressure and cancellation

The [counter service](../../crates/ritsu/examples/counter.rs) opens 128 loopback
connections in batches of 16. The accept task hands sockets to a single
counter through a four-slot bounded queue. Clients exchange fixed-size frames.
The coordinator checks all acknowledgements, the final total and termination
under one deadline. This is a controlled integration workload without retries,
persistence or authentication. It makes no delivery guarantee after failures.

`ritsu::sync` provides synchronization and channel types.
`CancellationToken` is cooperative and sticky across clones. The waiter
registers with the native Event, then checks the atomic flag again. The
[registration model](../../crates/ritsu/loom/tests/cancellation.rs) assumes
serialized registration and notification. Removing the second check exposes
a lost notification. Cancellation does not preempt blocking code.

Run `cargo +stable run --release --locked -p ritsu --example counter` to
exercise the complete loopback service locally.

## Linux driver and monotonic timers

The [Linux reactor](../../crates/ritsu/src/io/linux.rs) registers nonblocking
descriptors through rustix with edge-triggered read and write interests.
Every registration has a unique token. Dropping Async deletes the token
before removing the descriptor. Late events target the old interest object
or miss the table, even after descriptor reuse. Error and hangup wake both
directions. A half-close wakes readers. The queue lock is released before
notification. Each operation spends a cooperative checkpoint, retries
interrupted syscalls and subscribes before retrying a WouldBlock result.
Only a second WouldBlock with a listener can suspend. Multiple readers may
race for a byte. A wake does not reserve it.

The Async wrapper supports new, get_ref, into_inner, read_with, write_with,
readable, writable and [poll forms](#hand-written-polling). It implements the operations used by Ritsu, not
the entire async-io API. Do not use it with regular files or modify the
shared descriptor's nonblocking flag. Stream supports TCP peer and local
addresses, NODELAY, half-close and vectored writes. UdpSocket supports
connected send and receive. Unix streams support half-close and vectored writes.

Threads with the [worker driver](../driver.md#timers) fire their own timers. For
all others, the [timer worker](../../crates/ritsu/src/io/time.rs) orders by absolute Instant
and then registration number. Timer::after, at and never are one-shot.
Dropping or resetting a timer removes its pending entry. Poll again after
a reset. A callback already claimed can wake its previous owner. Timeout
and deadline prefer a ready operation. Intervals are a separate policy.
The reactor and timer thread are lazy process-wide services. Both isolate
individual wake panics. They assume callbacks return, thread creation
succeeds for timers and the OS wait service remains live. Busy shutdown,
fork handling and per-runtime service shutdown are open.

## Shared byte interfaces and resource ownership

AsyncRead and AsyncWrite accept borrowed slices or transfer an OwnedBuffer
through read_owned and write_owned. A completed operation returns its
result and the same allocation, including on errors. BufferPool preallocates
a fixed number of initialized fixed-size arrays. Grants and cached arrays
share a mutex. Drop clears the bytes before locking, then pushes the
array and transfers its credit before unlocking. Callbacks run afterward. Cancelling a readiness operation releases the buffer, because no
syscall retains a borrow across a wait. Do not extend this rule to submitted
kernel completions. The [file path](../files.md) retains its separate owned Vec
contract.

| Evidence | Scope and gap |
| --- | --- |
| [Verus](../../crates/ritsu/proofs/readiness.rs) | Checks production token, direction and listener decisions, free-list transfer and one round trip. Assumes serialized access, permit accounting and capacity. |
| [Loom](../../crates/ritsu/loom/tests/readiness.rs) | One persistent edge racing subscription. Removing the recheck strands the reader. The model assumes a single consumer and serialized notification. |
| [Tests](../../crates/ritsu/tests/readiness.rs) | Cancellation after permit selection, initialized allocation reuse, timer replacement, TCP shutdown, connected UDP and the subscribe gap. |
| Refinement and liveness | No full proof of descriptor lifetime, timer delivery, syscall visibility or lock fairness. Rustix, the kernel, standard-library primitives and thread scheduling remain trusted. |

## Adapter comparison

Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin readiness`
on Linux. The [raw samples](../../perf/readiness.csv) use Rust 1.101.0 on shared
x86_64 AMD EPYC 9V74. The same LocalExecutor exchanges eight-byte messages
with a blocking Unix socket echo peer. Eight alternating-order rounds
per adapter each discard 128 warmups and measure 4,096 round trips.
Medians of the per-round order statistics in microseconds follow.

| Adapter | p50 | p99 | p99.9 |
| --- | ---: | ---: | ---: |
| Native Linux | 25.46 | 62.42 | 176.53 |
| async-io | 23.74 | 56.24 | 167.11 |

The native median was 7.3% higher in this run. Shared-host variance is
substantial. Repeat on isolated hardware before making performance claims.
This comparison does not benchmark timers, pooled buffers or kernel completion.

## Terminal readiness failures

A non-interrupted epoll wait error seals the table under the registration
lock. The owner detaches the weak entries and wakes both directions outside
the lock. Existing descriptors can still complete immediate operations.
A would-block retry checks the stored error before subscribing or waiting,
including the retry after subscription. A later failure detaches that
listener, even before its first poll. A fresh registration can acquire a new
reactor. A registration already racing shutdown can return the setup error.
No descriptor or operation is migrated or replayed.

The shared retry proof covers listener ownership at the failure cuts.
The Loom test assumes release publication and serialized listener delivery.
Unit tests inject a fatal error into a private reactor. Rustix, OnceLock,
the table lock and actual OS error delivery remain trusted.

## Periodic deadlines

Use `time::Interval::new(period)?` for an immediate first tick, or
`Interval::at(first, period)?` for an absolute first deadline. Zero periods
are rejected. Each tick returns its scheduled instant. A pending tick
can be cancelled without advancing the schedule. Overflow exhausts the
interval until an explicit reset. Tick charges cooperative budget even
when the deadline already passed.

| Policy | Next deadline after a late tick |
| --- | --- |
| Burst (default) | Previous deadline plus one period |
| Skip | First strictly future slot on the original schedule |
| Delay | Observation time plus one period |

Delay can pace a single sequential consumer. It does not accumulate
unused permits. The virtual clock supplies `interval_at` in nonzero
integer ticks. Both implementations execute the same verified policy
arithmetic. Monotonic clock observations, timer registration, conversion
from Duration and scheduler progress are outside the arithmetic proof.

### Exact transfers

TCP and Unix streams support vectored reads, exact reads and complete
writes. Keep an `io::Transfer` over a borrowed slice to resume from
the confirmed prefix after cancelling a wait. Its position advances only
on positive in-range counts. Zero on a nonempty suffix reports UnexpectedEof
or WriteZero. Empty transfers do not touch the driver. Interrupted calls
retry with a cooperative checkpoint. The [cursor proof](../../crates/ritsu/proofs/buffered.rs)
checks monotone progress and bounds over a finite sequence of counts.
The cursor cannot account for unreported side effects on an arbitrary
underlying driver. Never automatically resubmit an ambiguous file write.

## Blocking job completion

A worker catches job unwinds before dropping the reply sender. Closing the
reply can call an arbitrary waker, so notification and panic payload cleanup
have separate unwind guards. Secondary string panics are dropped normally.
An unknown secondary payload from a panicking destructor is intentionally
forgotten to bound recursive destruction. Arbitrary code can still abort,
panic while already unwinding, block forever or fail to wake its caller.
A discarded result can also panic on the observer's thread.

[The executable proof](../../crates/ritsu/proofs/blocking.rs) composes a real
channel dequeue, the worker's success or failure routing and the publication
slot operations. It checks that a reply is published, returned for disposal,
or closed on panic. The queued closure is represented by its captured sender
at the dispatch cut. Its result is an input. The proof does not verify closure
execution, mutex linearization, concurrent observer destruction or unwinding.
[Conditional service](../../crates/verus-async/temporal/blocking.rs) projects
a tracked entry through FIFO predecessor removal and eventual settlement.
This assumes fair dispatch, terminating work and cleanup, and an observer
state sampled at publication. Settlement includes closed receivers. Client
repolling and progress of the OS remain separate obligations.

### Sequential blocking comparison

Run `cargo run --release --manifest-path perf/Cargo.toml --locked --bin blocking`.
[Samples](../../perf/blocking.csv) used a shared Linux AMD EPYC 9V74 host with
nine visible CPUs and stable Rust 1.101.0. One warmup preceded nine rounds
of 2,048 checked integer offloads each. Order rotates. All futures are
driven by the same Ritsu local executor. Ritsu and Tokio use one blocking
worker each. Smol manages its shared pool. One job is outstanding at a time.

| Median across rounds | Total ms | p50 µs | p99 µs | Allocations/job | Bytes/job |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ritsu | 26.76 | 12.57 | 28.74 | 2 | 72 |
| Tokio | 29.68 | 12.55 | 40.89 | 1 | 256 |
| Smol | 30.10 | 13.11 | 31.92 | 1 | 56 |

Counts are process-wide. Queue saturation and real file latency are outside
this test. Ritsu pays for a boxed job and a separate reply. Keep the safe
implementation until a combined allocation can retain both independent
lifetimes and demonstrate a repeatable gain.

### Terminal driver service

A failed reactor now stops both would-block and interrupted retries.
An operation that succeeds independently can still return success.
The timer and epoll dispatchers isolate notification panics with the
same payload cleanup rules as blocking jobs. A panicking callback can
still strand its own task. The other callbacks retain their wake rights.

[Driver service](../../crates/verus-async/temporal/driver.rs) checks that
detaching the concrete listener map makes the tracked ticket ready on
repoll, including a first poll after detach. It also checks terminal
error routing for the two retry paths. Eventual observation assumes
finite earlier callbacks, fair batch service, an effective wake, poll
budget and a returning syscall. This proof does not cover kernel delivery,
the iterator, a nonreturning callback or descriptor reuse in the OS.
The negative control accepts no restart on a terminal interrupt.

### Buffer return and cancellation

[The recycling proof](../../crates/ritsu/proofs/recycle.rs) checks every
iteration of the production clearing loop. It covers the initialized prefix
used for alignment as well as the exposed bytes. Spare capacity is outside
the claim. Recycling happens before publishing the credit. Within a critical section
each cached entry corresponds to a free credit, a selected waiter, a permit
in transit to checkout or an unpublished return. The credit accounting
uses actual live and queued ticket counts. It includes poll and cancellation
and proves a successful poll has backing storage. Loom interleaves
cancellation, clearing and release. The mutex, execution of Drop,
allocation identity and callback behavior remain trusted.

A one-slot reuse benchmark alternates Ritsu with the same vector cache
using Tokio's owned semaphore. On the same host and toolchain as the
blocking comparison, each size ran one warmup and seven measured rounds
of 8,192 uncontended cycles. These are median p50 / p99 times in ns.
Both implementations recorded zero allocations after construction.

| Bytes | [Original fill](../../perf/buffer-pool-fill.csv) | [Verified loop](../../perf/buffer-pool.csv) | Tokio permit with fill |
| ---: | ---: | ---: | ---: |
| 64 | 60 / 81 | 60 / 71 | 50 / 51 |
| 4096 | 100 / 101 | 100 / 110 | 70 / 90 |
| 65536 | 661 / 811 | 661 / 681 | 641 / 701 |

Run `cargo run --release --locked --manifest-path perf/Cargo.toml --bin buffer_pool`.
The loop preserved median latency here. The small-buffer gap motivated an integrated cache.

The [integrated measurements](../../perf/buffer-pool-integrated.csv) use
one mutex for the cache and FIFO credit state. In the same size order
the median p50 / p99 pairs were 50 / 60, 90 / 101 and 651 / 661 ns.
The Tokio permit comparison in that run gave 50 / 51, 80 / 81 and
641 / 651 ns. Ritsu avoids a second mutex and an extra Arc per lease.
The verified transfer cuts still apply. The reentrant wake test checks
that no queued grant is available to a new caller. Contention, hardware
variance and kernel latency require separate measurements.

The [temporal loan client](../../crates/verus-async/temporal/loans.rs)
combines cleaning and FIFO release, then maps a selected waiter's actual
poll to an entry pop. A live target eventually receives a buffer under
continuing returns or forwarding and fair repoll. Removing the pop fails
the selection postcondition. The theorem assumes serialized inventory
updates, initialized storage, nonexhausted ticket IDs, cancellation of
other waiters only, and a finite number of older tickets. A caller
retaining the last buffer indefinitely can prevent progress.

### Linux readiness registration and loopback cost

One reader and one writer can each borrow a slot embedded in the
descriptor's interest record. A generation identifies the live listener.
The last generation may be used once. Concurrent and later overflow
listeners use the broadcast queue, allocated on first contention.
Detach, replacement and cancellation move wakers out of the lock before
running callbacks or destructors. Delivery to the two paths need not be
simultaneous. Each path subscribes before retrying the syscall. A stale
edge can cause another attempt but cannot make a syscall succeed.

[Shared steps](../../crates/ritsu/src/io/edge_steps.rs) and
[ownership checks](../../crates/ritsu/proofs/edge.rs) cover stale
cancellation, replacement and disposal of abstract callback resources.
The [temporal check](../../crates/verus-async/temporal/edge.rs) requires an
event or failure, actual delivery and fair repoll. It excludes a cancelled
target. Epoll, mutexes, actual waker callbacks and the two-path dispatch
loop remain trusted.

Run `cargo +stable run --locked --release --manifest-path perf/Cargo.toml --bin network`.
The [client comparison](../../perf/src/bin/network.rs) uses the same Ritsu
local executor, blocking echo peer, eight-byte messages, 128 warmups and
4,096 checked replies per sample. Client order alternates across eight
rounds. Allocations count the entire process during measured exchanges,
excluding connection setup. Linux 6.18.64, AMD EPYC 9V74 guest, stable
1.101.0, shared host. The smol client uses its own I/O reactor.

| Client | TCP p50 / p99 (µs) | UDP p50 / p99 (µs) | TCP / UDP allocations |
| --- | ---: | ---: | ---: |
| [Ritsu before](../../perf/network-before.csv) | 25.8 / 76.2 | 35.2 / 91.8 | 4088 / 4090.5 |
| [Ritsu embedded](../../perf/network-after.csv) | 27.5 / 68.3 | 33.6 / 81.0 | 0 / 0 |
| smol in second run | 32.6 / 75.1 | 22.1 / 69.6 | 4091 / 4091.5 |

Values are medians across rounds. [Affinity runs](../../perf/network-affinity.csv)
show a single-CPU gap against smol on both transports. Embedded registration
improved one-CPU TCP p50 from 7.85 to 7.73 µs and UDP from 6.36 to 6.31 µs.
The two-CPU run varied strongly even for the unchanged smol control.
The first two-CPU TCP run with embedded registration recorded one allocation
in one round. There is no general zero-allocation or latency guarantee.

The embedded path requires the opt-in feature `inline-readiness` on Linux.
Add `--features inline-readiness` to the benchmark command for this variant.
[Four two-CPU pairs](../../perf/network-pairs.csv) alternate the old and
new binaries on CPUs 6 and 7. Across 32 samples per client, Ritsu TCP p50
rose from 17.7 to 27.2 µs and UDP from 16.9 to 22.5 µs. The unchanged
smol client's TCP moved from 25.0 to 22.2 µs and UDP from 20.1 to 22.1 µs.
Keep the broadcast path as default. Investigate scheduling and syscall
retry counts on isolated cores before promotion.

### Deadline disposition

Both absolute and relative deadlines poll the operation first. If a
value is ready the timer is never polled on that turn. A pending
operation loses to an elapsed timer. Dropping the wrapper cancels
observation and cannot undo completed side effects.

The [deadline service proof](../../crates/verus-async/temporal/deadline.rs)
starts when the driver has examined a time at or past the target.
The rank counts due registrations plus a final observation step.
Each driver turn removes a due key. Competing cancellation or late
registration cannot increase the rank. Fair driver turns, callback
delivery, terminating polls and eventual repoll of a live target are
required. A reset changes the target and starts a new obligation.
The Rust mapping of Instant to ordered ticks and the Condvar remain
external. Miri checks a pending operation dropped once and a ready owned
value surviving a tie. Loom checks competing detach and cancellation.

### Idle Linux reactor shutdown

`internal::shutdown_idle_reactor()` joins a running idle reactor. It returns
false if none is available, a client still holds it, or it would join
itself. A successful attempt registers a one-off readable eventfd at
reserved token zero and detaches the worker under the registry lock.
Joining happens after unlocking. A concurrent registration can create
a replacement before the join returns. A callback that never returns
can delay a join. Do not hold locks needed by callbacks during shutdown.

Registration uses F_GETFL and sets O_NONBLOCK with F_SETFL when needed.
The change avoids a Miri variadic type error on the rustix libc FIONBIO
path. Aliases must not change status flags concurrently. Miri exercises
close for EOF because it cannot half-close a socketpair. Native tests
still use shutdown. Loom exercises client acquisition against detachment.
The registry mutex, Arc accounting and epoll signal delivery are trusted.

### Resumable pooled copies

`CopyState::new(pool.acquire().await)?` takes one nonempty initialized
loan. Keep the state and call `run(&mut source, &mut sink)` until EOF.
It never reads past an outstanding write. `written()` counts confirmed
bytes and `pending()` exposes the unsent suffix after cancellation or
error. Drop returns the loan. A successful copy does not flush or close
the sink. The count stops before any read beyond u64::MAX bytes.

For a length-delimited body, call `run_to(&mut source, &mut sink, target)`
with an absolute position. Retry with the same target. A fresh read
never extends past that position. A smaller limit after cancellation
leaves any excess pending bytes in the loan. A position below the
confirmed count is invalid. A short frame returns UnexpectedEof.
The loopback test separates two frames on an open connection and reads
the delimiter directly from the socket between calls.

Retry only if cancelled underlying calls cannot have unreported effects.
In particular a dispatched file operation may advance its OS offset
even after dropping the future. [Copy checks](../../crates/ritsu/proofs/copy.rs)
establish a byte partition for honest completion counts, including short
writes and over-report rejection. The [loopback test](../../crates/ritsu/tests/byte_stream.rs)
uses the same public copy state for both directions.

### Copy throughput and finite-stream progress

[Raw pairs](../../perf/copy.csv) use Linux on one guest CPU (EPYC 9V74),
Rust 1.101.0 release, four alternating binary pairs, one warmup and
eight rounds of 256 copies per cell. Both clients use an 8 KiB stage,
a preallocated destination and the same local executor. The benchmark
checks every destination. A includes repeated loan projection. B borrows
the initialized slice once per call and preserves per-operation charging.

| Bytes / write limit | A p50 ns | B p50 ns | smol in B p50 ns | B / smol p99 ns |
| --- | ---: | ---: | ---: | ---: |
| 256 / 8192 | 160 | 155.5 | 130 | 180 / 131 |
| 131079 / 8192 | 3175 | 3135 | 3435 | 3421 / 3896 |
| 131079 / 251 | 6350 | 5849 | 4847 | 11363 / 7090 |

Ritsu recorded zero allocations in the measured intervals. smol
requested one 8 KiB buffer per call. The destination flush is a no-op.
The short-write path remains slower than smol. Keep the single borrow
and the cooperative budget. [Finite-stream progress](../../crates/verus-async/temporal/transfer.rs)
counts unread bytes twice, unwritten buffered bytes once, and one EOF
probe. Reads and successful writes lower this rank. Service requires
terminating I/O, finite interruptions and repoll after suspension.

### Immediate edge retries and the inline Event head

A competing reader may drain the socket before a notified observer retries.
If every registration becomes ready before first poll, the old loop could
continue in a single turn. Ritsu now charges after the listener resolves.
The syscall recheck after registration is still immediate.
[Retry rank](../../crates/ritsu/proofs/edge_budget.rs) checks the shared
listener and budget decisions. Each retry spends one of twice the
remaining credits plus one free recheck, or yields. This assumes a
Ritsu budget scope and returning callbacks. A regression drives 128
failed attempts and observes a self-wake before the next syscall.

[Four alternating pairs](../../perf/network-event.csv) use the network
binary with and without inline-readiness after Event gained its own
inline head. Stable 1.101.0 release on a shared AMD EPYC 9V74. Affinity
restricts placement without isolating the CPUs. Each Ritsu cell is the
median of 32 rounds of 4,096 exchanges. Smol combines 64 rounds.
Cells are p50 / p99 in microseconds.

| CPU affinity | Protocol | Default | Embedded | smol |
| --- | --- | ---: | ---: | ---: |
| 7 | TCP | 7.74 / 17.98 | 7.69 / 18.33 | 5.71 / 17.60 |
| 7 | UDP | 6.30 / 12.23 | 6.28 / 14.05 | 4.96 / 11.96 |
| 7–8 | TCP | 27.50 / 59.21 | 27.29 / 53.33 | 28.28 / 58.52 |
| 7–8 | UDP | 24.88 / 59.37 | 25.13 / 47.66 | 25.90 / 55.48 |

Both Ritsu builds had a median of zero measured exchange allocations
after warmup. Single-CPU medians still trail smol. Keep the optional
path off by default given the mixed tail results.

### Idle timer shutdown

`internal::shutdown_idle_timer()` returns true after joining an idle worker.
A missing worker, a registered deadline or a call from the active
worker returns false. The call can block on an already detached wake.
Never join while holding a lock required by that callback. Concurrent
registration may start a replacement even before the join returns.
Timer stamps and the examined monotonic frontier survive replacement.

The worker identity and registration are protected by the deadline
mutex. The old worker checks its identity on every locked turn, including
after returning from a callback. A shutdown broadcasts under the lock
before registration can publish a successor. [Clock ownership](../../crates/ritsu/proofs/clock_owner.rs)
checks both lock orders and the no-self-join rule. Loom covers queue
ownership, and the real thread test checks cancellation, self-join and
repeated concurrent restart under Miri. Thread identity, monotonic time,
condition variable delivery, mutex fairness and callback return remain
assumptions. This API is process-wide and independent of executor drop.

[Clock comparison](../../perf/clock-shutdown.csv) pairs the new clock with
the 1df282db baseline on shared CPUs 7–8 (AMD EPYC 9V74, stable 1.101.0).
Eight pairs alternate order. The CSV gives each process median and
maximum over 12 batches after warmup. Across the 96 batches of 1,024,
Ritsu register, refresh and cancel medians changed from 92.7 / 47.9 /
60.7 to 92.2 / 50.6 / 60.0 ns per timer. Smol in the latter runs measured
102.6 / 25.2 / 71.8 ns. With 64 timers Ritsu measured 71.3 / 34.3 / 32.8
and smol 46.2 / 25.5 / 11.3 ns. Keep the explicit shutdown path and
track refresh cost. These measurements do not include join latency.

## macOS readiness

The wrapper provides the Ritsu subset listed above on every target. Code
using other async-io methods through the former re-export must use that
crate directly. Each wrapper registers its descriptor once with a shared kqueue
for edge-triggered reads and writes, following the epoll driver. An event
looks up one token. Its cost does not depend on idle registrations.
Drop deletes both filters before it releases the descriptor. Tokens are
never reused by a worker, so a stale event cannot reach a successor.

kqueue identifies filters by descriptor number. Adding a number twice would
silently redirect the first owner's events, so a second wrapper for a
registered number fails with AlreadyExists. Duplicated descriptors are
independent. Idle shutdown requires that no wrapper is alive, as on Linux.
Socket creation and setting close-on-exec are separate syscalls on this
path. Coordinate with concurrent fork/exec if inheriting a new connection
would be unacceptable. The native tests cover repeated edges beside idle
peers, writer backpressure, closure, broken pipes and duplicate numbers.
The filter calls and kernel edge delivery have no proof.

One active Unix socket pair exchanged 1,000 bytes beside idle connections
on two workers. These are medians of three runs, alternating drivers, on a
heavily loaded ten-core Mac. Use them for the trend, not absolute latency.

| Idle connections | poll p50 | kqueue p50 |
|---:|---:|---:|
| 0 | 21.4 µs | 13.4 µs |
| 250 | 313.9 µs | 13.7 µs |
| 2,000 | 16,488 µs | 12.5 µs |

#### Former poll driver

The previous driver enrolled a duplicate descriptor in a one-shot poll set
on each WouldBlock and scanned all pending registrations per event. It
has been removed together with its proofs. The results and checks below describe that driver.

[Apple CI](https://github.com/mkusaka/ritsu/actions/runs/51987435719/job/160737648852)
on ec1ea7cb passed the dependency audit, Clippy, socket tests and
[loopback comparison](../../perf/macos-poll.csv). Medians across eight
4,096-trip rounds, in microseconds per round trip, were as follows.

| Protocol | Client | p50 | p99 | Allocations per trip |
|---|---|---:|---:|---:|
| TCP | Ritsu | 42.54 | 149.52 | 7.00 |
| TCP | smol | 39.85 | 155.29 | 2.00 |
| UDP | Ritsu | 47.46 | 160.56 | 6.99 |
| UDP | smol | 31.94 | 144.60 | 1.99 |

This is one hosted runner. The first version allocated snapshot, poll and
delivery vectors per cycle. The revised worker reuses ownership vectors
and keeps zero or one pending descriptor on the stack. The high-water
vector capacity persists until worker shutdown. The fault test closes the
control stream while 32 registrations are live, races one cancellation,
requires BrokenPipe on all 31 remaining receivers and starts a new worker.
[Snapshot reuse on 471f59da](https://github.com/mkusaka/ritsu/actions/runs/51988102676/job/160739770702)
passed the Apple fault test. In [eight rounds](../../perf/macos-reuse.csv),
median allocations per trip fell to 3.00 TCP and 2.98 UDP. Ritsu p50
was 72.38 and 64.96 µs respectively, versus 57.69 and 43.29 for smol.
Absolute timings varied between hosts. Latency parity remains open.

### Borrowed Linux readiness registrations

The default epoll backend stores both wait queues inside the descriptor's
shared interest object. The listener borrows its queue for the duration of
the operation. The public Event still supports independently owned listeners.
Both paths serialize checking the inline head and overflow tree under the
queue lock before skipping an empty notification. Failure and readiness
callbacks still run outside the lock. The inline-readiness feature retains
its separate direct slot implementation.

The [first experiment](../../perf/socket-registration.csv) compared owned
listeners with borrowed registrations. The single-CPU UDP p99 moved
from 11.20 to 17.41 µs. A [second experiment](../../perf/socket-registration-guarded.csv)
also checked for an empty queue before detaching it. Each comparison
alternated two release binaries on a shared Linux host. Medians below
cover 32 rounds per binary, protocol and affinity, with 128 warmups and
4,096 measured iterations per round. The registration timer includes
adoption and disposal of both ends of a Unix socket pair. It excludes
the pair syscall. Allocation counters cover the full loop after warmup.
Run the socket_registration and network binaries in perf.

| CPUs | Workload | Owned p50 / p99 µs | Borrowed with check p50 / p99 µs | Peer in second binary p50 / p99 µs |
| --- | --- | ---: | ---: | ---: |
| 7 | Register pair | 2.21 / 29.16 | 2.13 / 28.43 | async-io 4.62 / 14.59 |
| 7 | TCP | 7.83 / 19.81 | 7.78 / 20.15 | smol 5.80 / 19.39 |
| 7 | UDP | 6.38 / 18.02 | 6.34 / 18.39 | smol 4.91 / 17.02 |
| 7–8 | Register pair | 7.19 / 20.98 | 7.08 / 20.64 | async-io 7.30 / 17.92 |
| 7–8 | TCP | 27.45 / 61.77 | 26.49 / 63.32 | smol 21.02 / 58.90 |
| 7–8 | UDP | 25.02 / 59.05 | 17.68 / 51.46 | smol 17.98 / 55.27 |

Ritsu registration fell from six allocations and 576 bytes to two and
480 bytes per pair. Async-io used two and 432 bytes. Ritsu's warmed
network exchanges retained a median zero allocations. The peer medians
also varied substantially between runs. The registration allocation
reduction is the basis for this change. Latency still needs replication.

### Preserving short-write throughput with an absolute copy limit

The [repeat](../../perf/copy-bound.csv) used one shared Linux guest CPU
(EPYC 9V74, CPU 7, stable 1.101.0 release). Six groups rotated the
order of the three binaries. Each measured cell contains 48 rounds
after exclusion of round zero, with 256 checked copies per round.
The existing copy benchmark runs to EOF. The columns report the median
of the round p50 values in ns. The smol column uses the final binary.

| Bytes / maximum write | Original 73c0b756 | Bounded bf320eb6 | Cached boundary | smol |
| --- | ---: | ---: | ---: | ---: |
| 256 / 8192 | 160 | 160 | 160 | 150 |
| 131079 / 8192 | 3610.5 | 3665 | 3530.5 | 2994 |
| 131079 / 251 | 6029 | 6319.5 | 5828 | 4922.5 |

The bounded implementation recalculated the limit at every short
write. The new loop computes it once for a pending suffix and uses
the validated length on refill. It polls the same cooperative charge
directly. Short-write p50 fell by 7.8 percent against the bounded
revision. The short-write p99 medians were 18,183, 18,968.5 and
11,016.5 ns respectively. The colocated smol tails also varied,
so these runs do not establish a tail guarantee. All Ritsu intervals
reported zero allocations. The remaining gap to smol is open.

### Connecting to one of several addresses

`TcpStream::connect_any` starts the first entry, alternates families in stable order while both remain and returns the first that answers, as
[RFC 8305](https://www.rfc-editor.org/rfc/rfc8305) describes it. `connect_host` resolves a name first and then does the same, and so does
the `TcpConnector` of ritsu-http. ritsu-compat adapts streams rather than connecting them;
its HTTPS client example benefits through `connect_host`.
Each occurrence, including duplicates, gets its own `per_attempt` from its start.
Use `timeout_at` around the whole call to include resolution and bound total time.

| Event | What follows |
| --- | --- |
| 250 ms since the last start | The next address starts. The others go on |
| An attempt fails, also by its own time limit | The next address starts at once |
| Eight attempts run | The next address waits until one of them fails |
| An attempt succeeds | The others are closed, then the stream is returned |
| The caller drops the future | All are closed |
| All addresses have failed | Return the original error of the last address in list order, including any OS error number |

- **One silent address costs 250 ms, two cost 500.** Before, each cost the whole time limit of an attempt, which is five
  seconds in ritsu-http.
- A server can see a connection that is closed at once. A client that connects often to a far server will cause that if
  the way takes longer than 250 ms.
- Eight limits descriptor and registration pressure per caller while allowing a new start every
  250 ms for the first two seconds even if nothing answers. This is a judgement, not an RFC limit.
- Fast path counts by inspection, before → after, for a first answer before the stagger:
  one `connect` future → one, one deadline clock read → one, one `timeout_at` → one.
  The list machinery adds **0 → 0 allocations and 0 → 0 system calls** beyond those operations,
  even for multiple addresses. Only the deadline changes. `pin!` keeps the first future in place;
  `FutureSet` is constructed only after the delay with a socket still pending.
- [Interleaving](../dial.md) puts the first IPv4 address after one silent IPv6 address, not four, and vice versa. The eight slots are shared.
- An empty list and a zero or unrepresentable limit are InvalidInput. An empty answer of the resolver is AddrNotAvailable. A resolver job
  that has begun can finish after its caller stopped waiting.

| Evidence | What it covers |
| --- | --- |
| [Random lists in virtual time](../../crates/ritsu/src/io/connect.rs) | The moment of each start, the answer and its moment, the most at a time, and that every socket is closed at the end, after an answer, after a failure of all and after the caller gave up |
| [Proof](../../crates/ritsu/proofs/connect.rs) of the production [steps](../../crates/ritsu/src/io/connect_steps.rs) | The first success is returned, an error only after every address has failed, and something always runs while the caller waits |
| [Real sockets](../../crates/ritsu/tests/sockets.rs), Linux | A listener with a full queue as the silent address |

DNS, the life of a descriptor, the readiness of a connect and the progress of the clock are outside of the proof.

The [socket client](../../crates/ritsu/proofs/connection.rs) projects
the post-writable decision used by both native TCP and Unix streams.
A failed socket query or pending socket error prevents a peer probe.
Only a successful probe transfers the stream. The terminal candidate
uses those observations with the production timeout and connect steps.
The control hides the terminal observation from the timeout race.
The OS supplies both results. Neither a writable notification by
itself nor a successful poll count is proof of peer identity.

The candidate poll client also composes the operation-first race with
the end of an attempt on pending, expired and ready observations. Its shared
[relation](../../crates/ritsu/proofs/shared/attempt.rs) feeds the
[termination argument](../../crates/verus-async/temporal/connect.rs).
Each remaining address costs two service steps before expiry and one
after expiry. Stuttering polls are free. Delivery of the deadline and
repoll after expiry must receive fair service. A cancellation can
terminate the trace early. The model abstracts opening a candidate,
cooperative rescheduling and the time to drop each socket. It gives
no wall-clock bound for name resolution or the OS.

### Bounded peer shutdown

Stream and UnixStream implement close_gracefully(max_unread, end).
The consuming call shuts down writes and waits for EOF while discarding
a bounded tail. It reports the discarded length on success. At the exact
limit the next read uses a one-byte probe. Receiving that byte fails
with InvalidData. The probe can consume one byte beyond the allowance.
Use this only when no more application data is needed. Dropping the
future closes the local stream. The peer may already have seen FIN.

The absolute timer bounds a pending wait. Another clock check before
each read bounds a continuously ready peer under clock progress. The
[shared close steps](../../crates/ritsu/proofs/stream_close.rs) require
a nonempty read and account for arbitrary positive prefixes. A finite
trace ending without EOF stays incomplete. Each accepted positive read
strictly reduces the allowance. Actual peer service, scheduling, clock
delivery and descriptor shutdown remain external.

## Cross-worker TCP controls

Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin worker_tcp`.
Every row verifies 256 warmup and 4,096 measured eight-byte exchanges on
one TCP_NODELAY loopback connection. All rows rotate through each
position. Report medians of the per-row percentiles. Allocations
cover the process during measurement and can include peer teardown.

- Fixed and stealing use Ritsu spawn_on with separate owners.
- Split uses two Tokio current-thread runtimes on distinct OS threads.
  Shared uses two workers in one Tokio runtime. Tasks may migrate or
  share a worker. Shared is a deployment comparison, not fixed placement.
- Native uses Ritsu sockets and its separate epoll thread. Tokio uses
  sockets registered with the executing runtime. Dedicated registers
  both Tokio sockets on a third thread driving only I/O. This control
  isolates the cost of moving readiness away from the polling threads.
  Tokio loops on readiness and try_read/try_write. Ritsu uses read_exact
  and write_all. Setup and registration precede warmup.

Record host load and CPU placement. The CI sample checks operation on
Linux but cannot certify isolation.

The suite worker-tcp of [CI](../ci.md) runs the
same comparison on Linux. It flags a sample as low
noise only if every allowed CPU was at least 95% idle in the two-second
windows before and after the run and each reported at most 1% steal
during measurement. These counters cannot exclude contention inside
a virtual machine. A flagged sample is still checked for balanced rotation,
sample counts and percentile ordering.

### Registration proof boundary

Verus can check the locked HashMap and HashSet transitions, including
duplicate rejection, rollback and stale lookup, using the standard key
models for integer tokens and descriptors. The macOS filter changes and
Linux epoll operations are external calls. Their effect, stable AsFd
identity, mutex exclusion and Weak upgrade semantics remain assumptions.
A deletion attempt must precede releasing the descriptor reservation.
Successful OS deletion cannot be inferred from the order of those calls.
A notification already holding an upgraded old interest can still finish.
It must never be redirected to the wrapper that reuses the descriptor.

### Linux placement decision

The [four-CPU run](https://github.com/mkusaka/ritsu/actions/runs/52010770131/job/160812356081)
at be98496f met the noise criterion (99% minimum idle in both adjacent
windows and zero reported steal). The [raw samples](../../perf/worker-tcp-linux.csv)
cover 331,776 measured round trips, plus warmup. Numbers below are medians
of per-round percentiles in microseconds.

| Placement | Readiness | p50 | p99 | p99.9 |
| --- | --- | ---: | ---: | ---: |
| Ritsu fixed | epoll thread | 37.26 | 52.22 | 57.12 |
| Tokio split | on each endpoint | 25.59 | 37.21 | 43.26 |
| Tokio split | separate Tokio thread | 39.20 | 54.00 | 59.35 |
| Tokio split | Ritsu epoll thread | 38.41 | 53.82 | 58.25 |
| Tokio shared | on workers | 13.73 | 20.77 | 28.72 |
| Tokio shared | separate Tokio thread | 44.50 | 60.23 | 68.29 |
| Tokio shared | Ritsu epoll thread | 41.89 | 58.09 | 63.89 |

Moving only Tokio readiness off its endpoint threads costs 13.61 µs
in the split control and 30.77 µs in the shared control. The next experiment
should
let a parked worker poll readiness, retaining a fallback for workers busy
in user polls. Keep owner affinity for started tasks until the cost of
migration is isolated. Shared Tokio changes placement and scheduler
policy together. Its additional advantage cannot be attributed entirely
to migration. Keep the current default until the worker-driven experiment
also measures fairness, CPU time and idle cost.

The [registry proof](../../crates/ritsu/proofs/registry.rs) checks the
actual HashMap insert, remove and lookup bodies and the HashSet operations
used on macOS. A descriptor projection couples fresh tokens to distinct
reservations. A failed installation restores the set and burns its token.
The shared macOS retirement function passes both tables to its deletion
hook. Verus checks that the token is absent and the descriptor still
reserved at the call, including rollback and an already drained live map.
Moving either table operation across the call fails the hook precondition.
After detach and reuse, a stale lookup returns None. Loom also races the
real lookup against replacement. The macOS fault test injects failure
after real filter installation and requires a deletion attempt on both
the syscall-error and per-filter-error paths. Native CI supplies the
platform check. The proof does not cover failures of the deletion syscall.

### Parked endpoint experiment

Run `python3 scripts/worker-tcp.py --parked` on Linux for ten rotating
rounds, each with 256 warmups and 4,096 measured trips. All five modes
use the same nonblocking stream, readiness subscription and payload.

Shared uses the process reactor, Dedicated a private reactor thread per
endpoint and Parked the endpoint thread itself. All three run one local
task per endpoint. Dedicated versus Parked holds the number of epoll
instances constant. Parked checks the local queue before sleeping and
waits only for socket readiness. It cannot serve external wakeups.

Interruptible polls a single root directly and registers a private eventfd.
It skips the local task queue, so comparing it to Parked cannot isolate
the cost of eventfd. The timed exchange exercises socket wakes. External
wakers and timers are tested separately. The interruptible loop also
checks for ready events after 32 consecutive polls without sleeping.
A regression test arms a reader before writing to its peer and keeps
self-waking. Without this check the reader never observes its edge.
The bound counts completed root polls, not time spent inside a poll.
These modes are test-only.

For an externally woken root, a parked thread must own a second source of
readiness. The pending bit is authoritative and eventfd interrupts a wait.
The owner clears the bit only immediately before a poll. A first remote
wake after that clear must signal eventfd even if the owner has not yet
entered the kernel. A wake on the owner only sets the bit because that
thread cannot be sleeping. An old interrupt can cause a spurious return,
but reading it cannot consume the pending bit. Wake handles borrow the
interrupt through Weak so retaining a handle cannot hold a descriptor
open after the driver exits.

The earlier three-mode, nine-round [four-CPU repeat](https://github.com/mkusaka/ritsu/actions/runs/52012176208/job/160816864676)
passed the noise screen in both stages. Minimum idle around the parked
experiment was 99.5%, with no reported steal. The [placement repeat](../../perf/worker-tcp-repeat.csv)
put fixed Ritsu at 55.84 µs and split Tokio at 33.41 µs. In the
[endpoint experiment](../../perf/parked-epoll.csv), shared, dedicated and
parked medians were 55.90, 56.32 and 33.73 µs. The corresponding p99s
were 81.08, 82.41 and 57.38 µs. Moving socket polling onto the waiting
owner cut median latency by 40% relative to a dedicated thread. Private
reactors alone had little effect. These are loopback results. Evaluate
fallback, cross-thread interruption and idle CPU before changing defaults.

The [four-mode run](https://github.com/mkusaka/ritsu/actions/runs/52013462268/job/160820979518)
passed the idle and steal checks (98.48% minimum idle before, 99% after,
zero steal). The [48 observations](../../perf/interruptible-epoll.csv)
give these medians across twelve rotations, in microseconds.

| Mode | p50 | p99 | p99.9 |
| --- | ---: | ---: | ---: |
| Shared | 54.28 | 80.13 | 90.36 |
| Dedicated | 55.75 | 82.93 | 94.14 |
| Parked | 33.09 | 56.66 | 69.63 |
| Interruptible | 33.21 | 55.10 | 66.82 |

The single-root variant stayed close to Parked in this sample. This
does not predict multi-task performance. A subsequent setup test forces
both eventfd exhaustion and kernel rejection of a non-pollable descriptor.
The driver choice precedes registration and construction of the future.
On setup failure the shared reactor services a pending read. The benchmark
rejects fallback samples. Recovery after a successful first poll,
resources escaping their worker and fallback during a long poll are open.

Local uses the same eventfd as Interruptible but spawns the endpoint on
the real local FIFO. The test-only queue signals the outer root after
dropping queue and signal locks. One tick runs per outer poll, so a
permanently runnable peer cannot bypass the socket check. A test drives
a timer, a busy task, an external wake and a socket reader concurrently.
The measurements time a single exchange task per endpoint. They do not
measure the mixed workload. The driver and queue are scoped to one run.

The [five-mode run](https://github.com/mkusaka/ritsu/actions/runs/52014351331/job/160823815617)
passed both noise checks. On this host the [local FIFO](../../perf/local-epoll.csv)
measured 23.23 µs p50 and 34.98 µs p99, compared with Dedicated at
38.97 and 54.59 µs. Parked measured 23.30 and 34.49 µs. The separate
[scheduler controls](../../perf/local-epoll-controls.csv) put fixed native
at 38.36 µs and split Tokio at 24.24 µs. These fixtures have different
execution policies. This run supports testing the local path under load.
It does not establish an advantage over Tokio. Compare within a host,
since absolute timings changed significantly across runners.

See the [subscription projection](../readiness-loop.md) for the native
retry loop and its connection to default listener storage.
## Hand-written polling

`Async::poll_read_with` and `poll_write_with` run a nonblocking operation
from a hand-written Future or stream. The caller keeps a `PollState` between
polls. It stores one registration per direction. A call that returns Pending
has registered the current waker, replacing any earlier one. A completed call
clears its registration. Dropping the state cancels both waits.

Each call attempts the operation before it looks at the registration, then
follows the same steps as read_with. A new registration is always followed by
another attempt. A stored one was created before the current attempt, so an
edge between two polls stays recorded in it. Reader and writer tasks wait on
different queues. Every waiting state of a direction is notified, so several
readers cannot take a wakeup from each other. They still compete for data.
Use one state per concurrently polled task and descriptor.

[Shared retries](../../crates/ritsu/src/io/readiness.rs) now serve both native
drivers. The first pending poll on a direction allocates its broadcast queue.
Later pending polls clone the queue owner without allocating while one task
waits. Descriptors that only use async methods never allocate it, but each
event takes one more uncontended lock. That cost has not been measured.

Targets without a native driver wrap async-io, which keeps one waker per
direction. The wrapper registers a shared waker there and forwards it to every
waiting state. Every operation spends cooperative budget as on the native
drivers, so a socket that is always ready cannot starve other tasks. Windows
CI covers this wrapper with the shared socket tests.

`PollRead` and `PollWrite` expose this for TCP and Unix streams and their
halves. The [compatibility crate](../../crates/ritsu-compat/README.md) builds
other ecosystems' traits on them.

## Split streams

`TcpStream::split` and `UnixStream::split` borrow a stream as a read half and a
write half for concurrent use within one task. `into_split` moves the halves to
separate tasks through one shared allocation. All halves implement AsyncRead or
AsyncWrite, so Transfer, CopyState and BufReader accept them. Use `as_ref` for
socket options and addresses.

Dropping an owned write half shuts down writes. The peer sees EOF even when the
task was cancelled in the middle of a message, so framed protocols must check
for truncation. `forget` releases the half without a shutdown. The descriptor
closes after both halves are gone. `reunite` restores the stream without
affecting either direction, for example before `close_gracefully`. Halves of
different streams are returned in the error. Borrowed halves never shut down
on drop.

## Socket options

| Need | API | Notes |
| --- | --- | --- |
| Reuse, IPv6-only, buffers and backlog before bind or connect | `SocketBuilder` with `listen`, `connect` or `datagram` | Linux and macOS. Listeners reuse addresses by default |
| Buffer sizes on an open socket | `set_recv_buffer_size`, `set_send_buffer_size` | Linux and macOS. The kernel can clamp them. Linux reports double |
| TTL, NODELAY | `set_ttl`, `set_nodelay` | TTL covers IPv4 only |
| Keepalive, linger | `set_keepalive`, `set_linger` | Linux and macOS |
| Look at data without consuming it | `TcpStream::peek`, `UdpSocket::peek_from` | The next read returns the same data |
| Broadcast and multicast | `UdpSocket::set_broadcast`, `join_multicast_v4` and related calls | Bind with address reuse for several receivers per host |
| Interoperate with std and other crates | `from_std`, `into_std`, AsFd, AsRawFd | The descriptor stays nonblocking |

Zero linger resets the connection on close. A positive linger blocks the
thread that drops the stream. Prefer `close_gracefully` for a bounded close.
macOS stores linger in 10 ms ticks and rejects more than 327 seconds here.
Linux rounds up to seconds.

`UnixDatagram` sends packets by path, to a connected peer or over a pair. A
full receiver queue makes senders wait. The kernel need not signal the sender
when another socket's queue drains, and macOS reports the condition as ENOBUFS.
A waiting send therefore also retries every 10 ms. This only costs work while a
queue is full.

## Stream trait contracts

| Operation | Contract | Exceptions in this workspace |
| --- | --- | --- |
| `AsyncRead::read` | Dropping a pending call loses no bytes. A later read returns them | `fs::File` on a pipe, terminal or other file that cannot seek |
| `AsyncWrite::write` | Dropping a pending call has written nothing, unless the implementation documents otherwise | `fs::File`, `Stdout` and `Stderr` can still apply a dropped write |
| `AsyncWrite::flush` | Pushes out a userspace buffer. Defaults to doing nothing | None |
| `AsyncWrite::close_write` | Flushes and signals EOF while reads stay open. Safe to repeat. Defaults to Unsupported | `fs::File`, `Stdout`, `Stderr` and `ChildStdin` keep the default. Drop `ChildStdin` to signal EOF |

Sockets and the byte pipe transfer only in the poll that completes the call.
BufReader keeps fetched bytes in its buffer and forwards writes, flush and
close_write to its source. A dropped file read seeks back by the number of
bytes read before the next cursor operation runs. Adapters for futures-io and
Tokio rely on the rule in those traits that a pending poll transfers nothing.
Helpers such as read_exact and write_all call these operations repeatedly. Use
Transfer or CopyState to resume them after cancellation.

### Checking counts from stream implementations

`append_some` checks both the offered limit and the vector's net growth on
success. It will not retry `Interrupted` after a length change. The old prefix
is still the stream's responsibility: inspecting the allocation address would
reject valid reallocations and would not detect in-place edits. Checking the
prefix contents would require preserving a copy on each read.

`read_some`, `poll_read_some`, the default `read_append`, `BufReader`,
`Transfer` and `CopyState` check before using counts as slice bounds or cursor
increments. TLS checks its ciphertext reads and writes through those helpers;
WebSocket checks appends and the write cursor. HTTP/1 validates its appends and
both its buffered write path and client upload cursor. HTTP/2 bounds counts by
the actual scalar or vectored offer before passing them to the output cursor.
The compatibility adapters reject oversized counts when passing them between
trait families. A zero read remains EOF for a nonempty offer and a zero write
is rejected by the loops that require progress, not by a single-write adapter.
There is no `sendfile` implementation to validate.

These checks validate counts, not which bytes the stream actually delivered.
No instruction counts were measured.

### Loaded epoll placement

Run `python3 scripts/worker-tcp.py --loaded` on Linux. Compare the shared
reactor with the interruptible private driver, both serving local tasks.
The client and server run 1/1, 8/0 or 0/8 continuously yielding peers.
Each case occupies each position once across six rotations. Each row
measures 4,096 eight-byte round trips after 256 warmups. The script
checks row order and percentile ordering before reporting the median of
each per-run percentile in nanoseconds. Treat noisy hosts as exploratory.
This compares executor and driver placement together.

[Linux run](https://github.com/mkusaka/ritsu/actions/runs/52020959004/job/160844974582)
at `c0197d29` produced [36 rows](../../perf/loaded-epoll-ci.csv).
Medians across six runs in nanoseconds follow.

| Client/server peers | Driver | p50 | p99 | p99.9 |
| --- | --- | ---: | ---: | ---: |
| 1/1 | Shared | 27170.5 | 37105.5 | 43340 |
| 1/1 | Local | 13024.5 | 19128.5 | 26374.5 |
| 8/0 | Shared | 33024.5 | 46274 | 52944.5 |
| 8/0 | Local | 18928 | 26680.5 | 33445 |
| 0/8 | Shared | 33195 | 45738.5 | 52088.5 |
| 0/8 | Local | 18808.5 | 26059 | 33340 |

All three comparisons favored Local on this host. Minimum idle after
the loaded run was 74%, below the 95% threshold, with zero observed
steal. Keep this result exploratory and rerun on isolated cores before
changing the default. A yielding peer does no application work.

### Fixed endpoints under competing runnable work

Run `python3 scripts/worker-tcp.py perf/target/release/worker_tcp --competing`
after building the release binary. Compare public Ritsu LocalExecutor
and Tokio current-thread tasks with one executor at each endpoint.
Labels give the runtime and the number of competing tasks on the
client and server. Each competitor yields to the same executor until
its endpoint finishes. The owner joins all competitors and checks each
ran at least once. Six rotations give each case one turn per position.

The eight-byte protocol, warmup and measured trip counts match the
idle controls. Allocation counts are process-wide during the timed
client window, so server completion can contribute. This comparison
includes both scheduling and the default I/O driver. It does not
measure a private reactor in production.

[Linux job 160863802449](https://github.com/mkusaka/ritsu/actions/runs/52026875283/job/160863802449)
passed the host noise check for both loaded harnesses. Minimum idle
before and after was 97.49% and 99.00% in the public comparison,
97.47% and 99.50% for placement. Neither recorded steal. Results
are medians of six per-run percentiles in nanoseconds.

| Client/server peers | Harness | p50 | p99 | p99.9 |
| --- | --- | ---: | ---: | ---: |
| 0/8 | Private fixture | 19284.5 | 27711.5 | 35308.5 |
| 0/8 | Ritsu | 34517 | 47461.5 | 54733 |
| 0/8 | Shared fixture | 34687 | 48528.5 | 61558 |
| 0/8 | Tokio | 18247 | 26620.5 | 33125.5 |
| 1/1 | Private fixture | 11653 | 19690 | 27396.5 |
| 1/1 | Ritsu | 27737.5 | 38057.5 | 46295 |
| 1/1 | Shared fixture | 28107.5 | 38543 | 45628.5 |
| 1/1 | Tokio | 11232 | 17892 | 25193.5 |
| 8/0 | Private fixture | 17791.5 | 28853.5 | 35053.5 |
| 8/0 | Ritsu | 34552 | 48043 | 56009.5 |
| 8/0 | Shared fixture | 34807.5 | 50226 | 110636.5 |
| 8/0 | Tokio | 18267.5 | 26134 | 32915 |

[Public comparisons](../../perf/competing-3b2d735a.csv) show a median
gap of 16.27 to 16.51 microseconds. The [placement experiment](../../perf/epoll-3b2d735a.csv)
supports prioritizing worker polling. The fixtures differ from the public
benchmark in executor setup and allocation instrumentation. Production
parity is still open.

### Delayed event identity

The registry client can check any finite number of successful replacements
on one descriptor before the counter runs out. It snapshots the routed
token and directions before replacement. An upgraded callback can still
address that original token. A stale lookup after each replacement has no
target and the new registration receives neither direction from the held
event. This relies on the upgraded interest remaining the same object.
The OS flag mapping and the success of a weak upgrade are inputs.

### Native shutdown publication

Both backends install the interrupt first, publish the stop flag with
Release and then interrupt the queue. Failure during installation leaves
the current registry entry intact. The caller removes the entry under
the registry lock and joins outside it. The [source check](../../scripts/driver-token.py)
compares these scopes and the two backends' calls to the shared flag
operations. Loom models causal notification with a second atomic.

The [SC history](../../crates/ritsu/proofs/registry.rs) tracks a monotone
flag under its atomic permission. The [weak client](../../crates/verus-memory/irc11/driver_stop.rs)
checks an initially clear flag with one successful publication. Reading
true acquires that publication. If the reader already observes the
publisher's view it cannot read the old false value. An unrelated wake
alone does not imply this ordering. Neither model proves kernel event
delivery or a time bound on joining the reactor.
