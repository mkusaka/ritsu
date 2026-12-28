# Linux io_uring file driver

Enable `ritsu`'s optional `uring` feature on Linux. The default TCP and
datagram reactor remains independent. Ritsu schedules the application and
routes owned requests to one dedicated io-uring driver thread.
The calling thread needs no Tokio runtime. There is no implicit blocking
fallback. An application can use [Policy::Auto](files.md) if setup may be unavailable.

```rust
use ritsu::{uring::Driver, LocalExecutor};
use std::{fs::File, io};

fn read_prefix(file: File) -> io::Result<Vec<u8>> {
    let driver = Driver::new(32)?;
    let request = driver.read_at(file, vec![0; 4096], 0)
        .map_err(|rejected| rejected.error)?;
    let mut done = LocalExecutor::new().run_until(request)?;
    driver.shutdown()?;
    done.buffer.truncate(done.result?);
    Ok(done.buffer)
}
```

## Kernel version

| Feature | Linux |
| --- | --- |
| Driver | 5.6 |
| Stall timeout | 5.11 |

Setup asks the kernel for read, write and nop with IORING_REGISTER_PROBE, and returns
`Unsupported` with a message if one is missing. Creating a ring is not enough: Linux 5.1 to 5.5
does that, but has no read and write without a vector, and completes each of them with EINVAL
([5.5](https://github.com/torvalds/linux/blob/v5.5/fs/io_uring.c#L3126),
[5.6](https://github.com/torvalds/linux/blob/v5.6/include/uapi/linux/io_uring.h#L108)).

| The probe is refused with | Meaning | Result |
| --- | --- | --- |
| EINVAL | The kernel is older than the probe, which came with 5.6 as well | `Unsupported` |
| Anything else, such as EPERM or ENOSYS | A filter allows the setup and not the probe | That error. `Policy::Auto` falls back on these two |

The driver does not guess in the last case, because a wrong guess fails every request.

## Admission and ownership

- Configure 1 through 256 slots. Setup returns kernel errors directly. The running thread owns one
  ring. A cloned `Handle` can submit from any application thread. Depths
  above one also need one nonblocking eventfd for arrival notifications.
- A permit covers both queued and executing requests. Admission never waits
  for a free slot. Rejection returns the original file and buffer with
  WouldBlock, BrokenPipe or InvalidInput. Use `File::try_clone` before
  submission if the caller needs its own descriptor.
- Each operation consumes a file descriptor, one vector and an absolute
  byte offset. Read length and write length are the vector length, excluding
  spare capacity. Requests reject offsets above i64::MAX and lengths above
  i32::MAX. Empty requests complete with zero bytes. Use regular files,
  avoid append mode and handle short operations. A successful write does
  not guarantee persistence.
- The worker races cancellation using the shared Gate. A successful cancel
  prevents dispatch. Once dequeued, cancelled requests release the file
  and return Interrupted with the unchanged vector. A failed cancel means
  the request was previously cancelled, started, finished or lost. Dropping an
  Operation makes the same attempt and abandons the reply. No operation
  requests kernel cancellation. The worker drains the completion even
  if the receiver disappears. In particular a write can still take effect.
- The inner result reports the byte count or operation error. File drop does not report close errors.
  A read may leave bytes beyond its returned count unchanged. The outer
  error reports driver loss, in which case ownership of the buffer cannot
  be recovered. Driver shutdown closes admission for all handles, drains
  accepted jobs and joins the thread. Call it outside the ring thread and
  avoid blocking an executor on slow storage. Dropping the driver closes
  admission and leaves the thread to drain independently.

## Validation

Run on a host permitting io_uring setup and file operations.

```sh
RITSU_REQUIRE_URING=1 cargo +stable nextest run --locked -p ritsu --features uring --lib --test uring
```

The native test writes disjoint offsets to an unlinked scratch file, checks
a read with excess vector capacity, EOF, a failed write and an abandoned
request, and drains outstanding work through shutdown. Without the strict
environment variable the test may skip kernel I/O for EPERM, EACCES or
ENOSYS. Run with `cargo +stable test --locked -p ritsu --features uring --test uring -- --nocapture`
to see the setup diagnostic. Deterministic tests exercise cancellation before
dispatch, admission limits, returned resources, invalid arguments and loss
of the completion sender without needing kernel support.

The gate tracks dispatch, cancellation, completion and loss of the reply owner.
File descriptors, channel internals, the semaphore, the io-uring crate, the kernel and eventual completion remain trust boundaries.

### Refill comparison

Use the same [probe](../crates/ritsu/src/uring/refill_tests.rs) on both
revisions: copy it into the test-only revision before the driver change.
Build each with `cargo +stable test --locked -p ritsu --lib --features uring
--release --no-run`. Run the printed test binary directly with `--exact
uring::refill_tests::refill_measurement --ignored --nocapture`.

* For `RITSU_REFILL_DEPTH=1` and `32`, trace before, after, after, before
  with `strace -ff -qq -y`. Count `io_uring_enter`, poll/ppoll, reads and
  writes on eventfds and all syscalls across threads. Divide by 16,640 reads
  including warmup. Startup, descriptor cloning and teardown are included.
* Without tracing, alternate order in seven pairs per depth per host. Each
  sample times 16,384 cached 4 KiB reads after 256 warmups. Require median
  paired throughput (old elapsed / new elapsed) ≥0.97. Repeat with the old
  binary on both sides for noise. Depth 2 measures admission to reply for
  a cached read beside a one-second socket read. Require less than 1 ms.

**Result: do not land.** Three separate GitHub-hosted Ubuntu 24.04 runners,
seven pairs fixed before the first run. The first run below passed the
`uring` suite (210 nextest passes, one skipped, both soaks) and all four
ordering tests ten times. All four failed on the old driver because the
cached read waited for the socket. The socket watchdog was one second.

| Runner | New/old depth 1 | Old/old 1 | New/old 32 | Old/old 32 | Beside socket: old median / new median / new max (µs) |
| --- | ---: | ---: | ---: | ---: | ---: |
| [A, EPYC 7763](https://github.com/mkusaka/ritsu/actions/runs/52359556643) | 1.0065 | 0.9751 | 0.9827 | 1.0003 | 1,000,261 / 38.5 / 43.3 |
| [B, Xeon 6975P-C](https://github.com/mkusaka/ritsu/actions/runs/52361246788) | **0.9503** | 1.0243 | **0.9650** | 0.9935 | 1,000,372 / 18.4 / 24.4 |
| [C, EPYC 7763](https://github.com/mkusaka/ritsu/actions/runs/52361880316) | 0.9901 | 0.9534 | 0.9946 | 1.0229 | 1,000,219 / 38.0 / 68.7 |

Calls per operation, mean of two traces per version. All six comparisons
had 0.00006 polls per operation and zero eventfd reads and writes on both
versions. These are cached-only waves, not the slow-socket workload.

| Runner | Depth 1 enters old → new | Depth 1 all | Depth 32 enters | Depth 32 all |
| --- | ---: | ---: | ---: | ---: |
| A | 1 → 1 | 7.0106 → 7.0110 | 0.3958 → 0.3203 | 2.8337 → 2.8626 |
| B | 1 → 1 | 7.0108 → 7.0108 | 0.3308 → 0.4656 | 2.8330 → 2.8748 |
| C | 1 → 1 | 7.0109 → 7.0110 | 0.3557 → 0.4014 | 2.8516 → 2.8420 |

Every latency sample passed. B missed both throughput limits. Old/old
medians alone ranged from 0.9534 to 1.0243, so these runs do not isolate
an implementation cost. Noise does not waive the limit.

### Second refill comparison: rule fixed before running

Start with six fresh free Ubuntu hosts, one job per host, at most two
concurrent. Add pairs up to twelve only while either depth has fewer than
four qualifying hosts. Pin owner and caller to distinct available CPUs if
possible. At each depth (1 and 32), run 25 triples, rotating A–N–B,
N–B–A, B–A–N. A and B are separate runs of the same old binary. N is
new. Each timed sample runs complete waves for at least 0.5 s after warmup.
Use reads/s. A host counts at a depth only if median B/A is in [0.985,
1.015]. Its score is median N/√(A×B), taking ratios within each triple.
Pass each depth if the median score across counting hosts is ≥0.97 and
none scores below 0.95. Do not discard other samples or round for decisions.

Separately try owner-thread user instructions per read with `perf stat`
(three samples per binary and depth, alternating order). If fewer than
four hosts qualify after twelve, use median old/new instruction cost ratios
across hosts with counters at that depth, requiring ≥0.97. Without those
counters the result is inconclusive. On a miss, profile depth 1, try at
most one ordinary-path repair and repeat this rule once on fresh hosts.

## Gate and concurrent file test

The [executable proof](../crates/ritsu/proofs/uring.rs) checks the Rust
transition body and a history invariant. At most one of dispatch or
cancellation can win. A successful finish requires a winner. Owner loss can
seal any unfinished request. Both terminal states reject further transitions.
See [last-consumer teardown](files.md#last-consumer-teardown) for the
resource release protocol. The [Loom tests](../crates/ritsu/loom/tests/uring.rs)
instantiate the actual CAS loop with Loom atomics. Verus assumes each
successful compare-exchange linearizes one transition. Neither check
establishes when the kernel stops accessing a buffer.

The strict native suite also uses eight producers on four Ritsu workers.
Each producer writes and reads its own 4 KiB block 16 times, reusing its
returned vector. After 256 total requests, the test shuts down the driver
and checks every final block through the standard file API. This checks
offset isolation and completion routing, not crash durability.


A separate strict test submits eight positional writes and races cancellation
on alternating requests. It joins the driver before observing any response.
It checks vector identity, cancellation outcomes, resulting bytes, and
admission rejection through a surviving producer. The test accepts either
race winner for each attempted cancellation.

## Kernel ownership boundary

The data SQ push in owner.rs publishes one initialized Vec range per
file operation. No SQPOLL, linked operations, multishot or skipped completions
are enabled. The thread retains each descriptor and allocation in ManuallyDrop
until a matching final CQE or an acknowledged recovery drain. A slot can
be reused as soon as its own CQE is taken. The low byte addresses the slot;
the upper 56 bits identify the submission wave. The last epoch is reserved.
On exhaustion the owner stops publishing and freezes outstanding work.

When idle the owner waits for a batch from the inbox. With every slot busy
it submits and waits for a CQE. With vacancies and live operations it submits
without waiting, then polls the ring and eventfd if the CQ is empty. The
owner arms notification **before** rechecking the inbox. A send or close
publishes before taking the arm and writing the eventfd. A stale signal
only causes another check. No wake operation competes for a data slot.
After a CQ window the owner drains up to the number of vacancies from the
FIFO and immediately submits the new wave. No slot is promised to a caller
whose admission was rejected. Ordinary shutdown still drains accepted work.

An in-ring `PollAdd` on the eventfd would combine submission and waiting
in one enter, at the price of an extra SQ slot and a non-data CQE to
recognize and rearm. On failure a sleeping poll could hold up `IO_DRAIN`.
The reaper would have to retain the eventfd, signal or cancel the poll
and recognize its completion and any cancellation CQE. External poll
leaves no wake request to reap.

## Loss and recovery

An enter failure, invalid completion or unwinding batch freezes submission
and closes admission. Recovery never submits a data SQE. Only an empty data SQ can receive a drain marker.
This depends on one owner, no SQPOLL, no external use of the ring fd,
and finishing each submission wave before publishing the next.

1. Before the first enter of **this wave**, none of its operations can have
   started. Otherwise a fresh acquire load of SQ head gives the unconsumed
   suffix length. An impossible length authorizes no early release. The
   initial dense wave is in index order. On refill the owner records slot
   indices in publication order and withdraws only the journal suffix, not
   a suffix of the slot table. Older flights may still occupy higher indices.
2. Read visible CQEs for all surviving slots. If requests remain, attempt synchronous
   ring cancellation with a 20 ms timeout and scan for up to 80 ms more.
   Cancellation is best effort. In this phase only a matching final CQE permits releasing
   a consumed request. Interrupted or unsupported cancellation does not
   change that rule. A write may already have taken effect.
3. Return each unsubmitted vector with an inner BrokenPipe (for sparse
   refills this happens before scanning for late completions). For requests
   still outstanding, release the reply permit and close the response.
   The caller sees outer BrokenPipe without receiving the allocation.
4. A late completion thread keeps the ring and unresolved storage. It
   drains visible CQEs, then may push a pointer-free NOP marked
   IOSQE_IO_DRAIN **only if the entire data batch was consumed and the
   SQ is empty**. It never submits a marker behind queued writes. The
   marker token is u64::MAX, outside the accepted generation range.
   A successful marker CQE proves previous operations finished even if
   the application missed an individual CQE. Release their allocations
   without inferring byte counts or retrying any operation. The result
   remains unknown to the observer.
5. A failed or absent marker is not evidence of quiescence. Continue to
   poll for individual completions every 20 ms. After five unresolved scans
   with a consumed marker, try at most one additional drain on the same
   empty, frozen SQ. Both NOPs cover the identical prefix. Either successful
   CQE suffices and the first witness remains valid during a second submit.
   The counter alone never releases storage. An unentered suffix, a
   permanently stalled kernel, or two missing markers and a missing CQE may
   retain storage indefinitely. If a thread cannot be started, the original
   worker continues draining and shutdown can block. No global byte limit
   applies. See the kernel's
   [drain ordering contract](https://man7.org/linux/man-pages/man2/io_uring_enter.2.html).

The [Verus client](../crates/ritsu/proofs/uring.rs) covers token matching,
a frozen prefix, rejection of premature withdrawal and a late take after
observer loss. A finite history client checks arbitrary tokens and failed
drain results. Seven mutations target token identity, prefix ownership,
submission behind a queued tail, failed markers, generation aliasing,
premature deallocation and mutation of an unentered tail.
Loom exercises real gate transitions with loss and cancellation. Miri
exercises reordered synthetic completions, permit return and late reclaim.
The strict Linux tests exercise actual zero, partial and full submission
boundaries, file contents and descriptor closure by the reaper. Another test removes a real write
CQE before dispatch and checks the descriptor closes after a marker, while
a later overwrite remains intact. They inject
the recovery boundary directly, without causing a kernel fault. The kernel
ABI, SQ measurements, eventual completion, callback behavior and raw pointer
lifetime remain trusted. See [io_uring_enter](https://man7.org/linux/man-pages/man2/io_uring_enter.2.html)
and the pinned io-uring crate's SubmissionQueue and register_sync_cancel.

### Batch ownership

One ring thread swaps an empty reusable deque with the nonempty inbox
under the channel lock. It processes the detached FIFO without callbacks
under that lock. Producers can fill the replacement deque while the
driver prepares the current generation. During refill the owner takes
individual requests instead of swapping the whole deque. The same admission permits
cover both queues and submitted work. A closing inbox still drains
accepted items. The channel proof checks the actual swap and its
preconditions. A missing swap is rejected by the mutation suite.

Late completion and drain paths isolate a panicking callback on a
returned pool permit. The observer can disappear before this callback
exists. A synthetic two-slot test checks both release paths in Miri.

## Physical recovery witness

The ring proof now tracks initialized nonempty copyable storage with
vstd PointsTo and Dealloc permissions. The SC execution wins Start,
rejects a stale Cancel CAS and branches at the frozen head. The
unentered tail returns its original image. A consumed entry can lose
the observer without losing its permissions. Across a finite CQ history
the allocation is reclaimed exactly when the matching data token or
a valid drain authorizes it. Otherwise the result carries the live pointer
and both permissions. The dropped-receipt mutation checks this distinction.

A submitted write preserves bytes. For a read the environment supplies
a possible post-I/O image and an upper bound on the modified prefix.
The proof preserves the suffix under this premise. Even after a missing
CQE, it cannot infer a successful read count. The proof does not derive
that premise from Linux. It models one allocation with vstd and the shared
decision functions. The actual Vec layout, system calls,
Rust atomics under weak memory and reaper progress are still trusted.

### Monitoring retirement after failure

Retain `let monitor = driver.recovery();` before shutdown. The native
driver returns a cloneable monitor. The file driver returns an option
for the selected backend on Linux with the uring feature.

A snapshot is absent until a failed batch enters recovery. Each update
is one coherent record of the frozen size, consumed prefix, payloads
still unresolved at that checkpoint, handoff to delayed recovery and
whether a drain was armed. A consumed prefix is conservative if head
information is invalid. Before the unentered tail is released, unresolved
can include those entries. At zero, the driver no longer holds payloads
from this batch. Callers can still hold a loan or a delivered receipt.
No snapshot establishes that a write succeeded. Observing the monitor
never retains the ring. No successful operation updates it.

## Conditional progress after disconnection

[The temporal proof](../crates/verus-async/temporal/recovery.rs) projects
one occupied slot through the executable data claim and drain decisions.
Once a matching completion or authorized drain is visible, the number of
entries ahead of that event decreases with each reaper step. Weak fairness
of consumption then implies release. The drain event represents the end
of a scan with all submissions consumed. The proof requires a finite prefix
and a stable order up to the event. The mutation control rejects ignoring
the data claim.

Starting before visibility needs a separate arrival assumption. The
kernel may never produce an observable witness. No fairness of the
worker alone suffices in that case. The ring iterator, OS scheduling,
pointer validity and actual thread startup are outside this projection.

### Pooled recovery

[The composed proof](../crates/ritsu/proofs/pooled_recovery.rs) starts
with a frozen vector owner and arbitrary initialized contents. Recovery
can return an unentered suffix or use a matching data CQE or authorized
drain. In those cases the client consumes the tracked owner, clears
the vector, pushes it onto the cache and accounts for the grant. In
all other cases it retains the pointer and deallocation rights and leaves
the queue, cache and free count unchanged. A negative control tries to
recycle an outstanding entry and must fail the terminal-event condition.

The tracked allocation represents the owner record. Its release does
not free the vector backing storage. The model assumes a valid descriptor,
stable allocation, a correct mapping of ring entries to owners, serialized
cache transitions and kernel writes restricted to the submitted slice.
It does not establish these premises from the kernel or the raw SQ push.

### Gate retries and visibility

The [SC client](../crates/ritsu/proofs/uring.rs) runs two contested CAS
operations using the same phase transition and result handler as the file
driver. Starting from queued, a successful competitor can start or cancel,
then finish or lose the request. No third successful competing modification
is possible. Rejecting directly from a stale observation still requires the
operation-specific authorization rules. This argument does not impose a
wall-clock bound.

The [iRC11 client](../crates/verus-memory/irc11/file_gate.rs) reuses the
packed queue RMW chain and failed observation lemmas. A terminal CAS
imports the preceding owner's view. A failed acquire CAS observing that
winner imports its published view too. Relaxing that acquisition fails
the visibility postcondition. The ordering constants, phase decisions
and failure handler are shared with production. Run `scripts/memory.sh`
with `IRC11_VERUS` configured. The pinned wrapper passes the expected
operand to update_fail on Err. The proof therefore requires an explicit
relation on the observed value. Binding that relation to a compiler
intrinsic, and mapping the kernel ABI, remain trust assumptions.

### Interrupted drain submission

Once the frozen SQ has no unconsumed data, the owner can queue
an initial drain NOP and at most one backup after consumption. A failed enter can leave that marker pending or consume it
without a successful return. Recheck the SQ after each attempt. Retry
only a sole queued marker on the next reaper pass. An inconsistent depth
disables the drain. An empty SQ permits recognizing the eventual matching
marker CQE. It cannot independently authorize reclamation.

The strict missing-CQE fixture injects interruption both before entering
and after real submission. It checks that the original write is never
replayed and the allocation stays unavailable until the backup
marker CQE. Repeated permanent failures can still retain the owner.

### Observing a failed batch

After disconnection, use `Recovery::wait_for_retirement` to await a
terminal snapshot. Before the first report this returns `None`. A
timeout abandons only the listener. It cannot authorize reuse, reset
the ring or force completion. Bound the wait when the kernel may
withhold both a completion and a usable drain.

The monitor publishes status before notifying listeners outside the
status lock. Registration precedes the second read. The shared
[decision](../crates/ritsu/src/report_steps.rs) and
[listener cuts](../crates/ritsu/proofs/retirement_wait.rs) cover the
terminal write racing enrollment, recheck and first poll. Loom detects
a missing recheck. Mutex ordering, OnceLock, actual callback delivery
and executor service remain assumptions.

### Physical outstanding count

The owner uses the same loop checked in
[retirement_wait](../crates/ritsu/proofs/retirement_wait.rs). It reports
zero exactly when all slots are empty. [Temporal retirement](../crates/verus-async/temporal/retirement.rs)
applies the driver's withdrawal, matching completion and drain helpers
to an arbitrary indexed slot. A successful removal decreases the physical
count by one. A duplicate or irrelevant event stutters. One report can
coalesce several removals. With weakly fair removal and observation, a
nonempty frozen batch reaches observation. These assumptions require
terminal evidence, owner service and eventual poll. No theorem supplies
kernel progress or verifies the entire owner loop.

### Detecting a stalled batch

`Driver::with_stall_timeout(capacity, interval)` opts into extended
enter arguments. Setup reports Unsupported if the ring lacks EXT_ARG.
The interval must be positive and fit in signed 64-bit nanoseconds.
`Driver::new` has no stall deadline. The partial-depth poll uses the same
remaining budget as a full-depth enter; inbox wakes do not renew it.

The budget starts after publication. Only a validated completion that
reduces a still-nonempty batch renews it. Interrupts, empty returns and
partial submission do not renew it. Expiry seals the whole driver and
uses the same frozen-SQ recovery as an enter failure. Shutdown reports
TimedOut. A completion racing expiry may still reach its observer during
recovery. Unsubmitted writes are never replayed. A timeout cannot prove
that an earlier write had no effect.

The interval bounds a kernel completion wait under normal scheduling.
It cannot preempt a blocking submission, callback, worker or kernel fault.
It is neither a per-operation deadline nor an upper bound on retirement.
[Shared timing decisions](../crates/ritsu/proofs/stall.rs) check
monotonic budget loss, renewal and the consumed prefix boundary.
The clock, EXT_ARG implementation and Linux completion contract remain
external. The strict native fixture consumes a write CQE without
dispatching it, waits on the empty CQ, then checks actual recovery,
pool identity and a later write that must survive without replay.

### Recovery diagnostics

`RecoveryStatus::retirement()` returns a partition only after all slots
have left the driver. Unsubmitted entries were withdrawn. Data CQEs
include completions observed before the failure. The remaining count
covers payloads returned by a confirmed drain without a matching data
CQE, which may have been delayed or lost. A marker never supplies an
operation result. The new public status field affects struct literals.

The shared partition calculation verifies conservation and rejects
nonterminal reports. The CQE classification assumes the sole owner
uses only the documented release paths. The kernel is outside Verus.
The strict native job measures 32 complete injected failures across
four lanes. Timings include ring setup, the deliberately lost write
completion, stall detection, cancellation, reaping, reacquisition and
the no-replay check. They are not isolated kernel latency measurements.

### Reaper creation failure

The ring owner holds the only inbox by value. It drops that inbox before
entering recovery, closing admission and rejecting every queued request
even when the current thread must reap a frozen batch indefinitely.
[The freeze check](../crates/ritsu/proofs/freeze.rs) consumes a separate
queue permission while preserving the payload and its initialized
permission. The real channel destructor and callbacks remain trusted.

The strict concurrent fixture repeats its 32 failures with the reaper
spawn function returning WouldBlock. It checks that spawn was attempted,
retirement happened on return, storage came back exactly once and the
later write survived. This models thread quota denial after ring creation.
It does not measure OS-wide exhaustion or promise a finite inline drain
if the marker or a required completion never arrives.

[Concurrent native stall run on 7d6c0df9](https://github.com/mkusaka/ritsu/actions/runs/51983656213/job/160725665936)
passed 60 tests. The 32 deliberate completion losses across four lanes
had a lower median of 105,989 µs and maximum of 107,394 µs, including
setup and verification. The 160-second and 30-second native workloads
completed 1,032,312 and 194,976 file operations with seven descriptors
at both endpoints. This revision predates the spawn-denial fixture.

### Submission extent and allocation identity

Both file backends use the same offset and signed completion bounds.
The ring [submission plan](../crates/ritsu/proofs/submission.rs) checks
the actual base pointer, initialized extent, direction, token and offset
before the unsafe push. The executable witness uses a frozen
batch and a typed array allocation. It checks provenance and size against
the deallocation permission, allows a read to replace a prefix, and either
frees storage after a matching terminal witness or retains it with the
same pointer. The negative control rejects replacing the extent with zero.

The driver obtains a pointer from mutable initialized storage before
handing it to the plan. The mapping from Vec or a pooled loan to the
typed proof allocation, descriptor validity, opcode builders, SQ push and
Linux access order still require trust. The proof does not model physical
DMA or derive the kernel completion guarantee.

[Concurrent reaper denial on ada2bfe2](https://github.com/mkusaka/ritsu/actions/runs/51984249549/job/160727551789)
passed 61 native tests. Four lanes ran 32 ordinary stalled operations
(lower median 106,257 µs, maximum 107,902 µs) and 32 with injected
thread creation refusal (106,025 and 106,440 µs). Each checked storage
identity and no replay. The separate short native workloads each ended
with seven open descriptors, matching their starting count.

### Gate history and payload transfer

[Gate loop](../crates/ritsu/proofs/gate_loop.rs) matches the load, CAS,
retry and return branches in the runtime. Under SC each gate carries
an append-only phase map. A reader receives a persistent record for the
phase it saw. At the next CAS that record agrees with the same gate.
Every failed strong CAS must advance the phase, so retries have finite
rank. Any two records for a gate exclude a successful start alongside
a successful cancellation, or normal finish alongside owner loss.

The read and write witness assumes a sole submitting owner and a frozen
SQ on the successful path. It carries the initialized allocation into
submission and terminal recovery. A failed start for this owner's fresh
request returns the unsubmitted allocation. The observer can only cancel.
The witness models the loss action without deriving its timing from
kernel calls. Additional proof loads compare persistent records under SC.
The production ordering uses Acquire and AcqRel. The separate iRC11
relations retain the observed-CAS premise described in [TCB](tcb.md).

### Disconnect during handoff

[Reaper transfer](../crates/ritsu/proofs/reaper.rs) uses the same
capacity-one commit and receive as the runtime. A spawn denial leaves
work on the owner. A rejected send returns the exact closure for local
execution. A committed send transfers it to the receiver. The witness
carries a submitted slot with its allocation rights through each case.
No thread outcome substitutes for a completion or successful drain.
The proof assumes a committed receiver runs. It does not establish OS
thread progress. The Loom fixture checks both sides of queue closure,
and Miri checks the original loan on a disconnected receiver.

The [weak gate bound](../crates/verus-memory/irc11/file_progress.rs)
derives at most two successful modifications from legal contiguous
updates. For any nonempty prefix of failed strong compare-exchanges
anchored to the initial acquire load, each miss advances the observed
timestamp. At most two misses are possible. This assumes the returned
failure value is the value actually read, with unchanged history at
each observed timestamp. It does not bound syscall or scheduling time.

### Composed ownership boundary

The [fresh request witness](../crates/ritsu/proofs/reaper.rs) starts from
typed allocation and a fresh SC gate. The admission result determines
whether a submission is prepared. A frozen SQ head separates the untouched
suffix from the submitted prefix. A read can replace only the allowed
prefix of its allocation. A data CQE can release the right before transfer.
Otherwise it goes through the capacity-one reaper channel or returns to
the local owner. A second CQ history allows a successful marker only for
a fully consumed batch and observed marker consumption. The failure result
retains initialized storage with its deallocation permission. The negative
control drops the consumption check and must fail the composed contract.

The witness tracks one slot through a batch of up to 256 entries. The
kernel history, phase of owner loss, adapter between typed storage and
a real buffer, raw descriptor validity, and identity of the reply remain
assumptions. Its success result denotes storage reclamation, independent
of the user-visible I/O result.

[Strict native run on 7c21fd7a](https://github.com/mkusaka/ritsu/actions/runs/51988775696/job/160741906899)
passed 65 tests with zero skips, including a deliberately hidden data CQE
and first drain CQE. That fixture drives five scans directly and checks
the second drain, retained storage, descriptor closure and later file image.
Separate four-lane single-loss measurements over 32 samples each recorded
106,000 µs lower median and 109,599 µs maximum with a reaper, versus
106,062 and 106,423 µs under spawn denial. These timings do not measure
double loss. The two native workloads completed 1,070,064 and 203,664 file
operations with descriptor counts of seven before and after each run.

### Repeated failure under load

The [native recovery workflow](../.github/workflows/recovery-soak.yml)
selects one test in an isolated process for 1,800 seconds. Each wave
hides four successful data completions and suppresses the first successful
drain notification on each ring in the real reaper loop. Two lanes inject
thread creation denial. Two more lanes hold the data CQE until the first
scan, one with simulated spawn denial. Each request verifies the overwrite survived,
the pool returned the original address, the observer disconnected and the
retirement report classified the payload as drained or directly completed
according to its lane. Descriptor and thread
counts must settle to at most their starting values within five seconds
after idle timer shutdown. An outer timeout covers a blocked owner.
The suppression switch exists only in test builds. This exercises a lost
notification after actual completion, not a kernel that cannot make
progress. The workflow runs on manual dispatch and changes to its definition.

### Aligned storage and repeated scans

[Aligned ownership](../crates/ritsu/proofs/padded.rs) splits a raw
allocation into a typed initialized byte array and a disjoint remainder.
The runtime shares the exposed-window calculation with this client.
The SQ plan contains only the aligned range. A lost observation preserves
the original base, provenance and both permissions. A terminal witness
permits joining them again before deallocating the original capacity.
The same client verifies both production slice functions on a Vec,
the untouched padding and suffix of a prefix read, and rejection of
completion counts above the exposed size even when they fit the Vec.
This uses a copy to model the kernel effect. AsRef dispatch and the
identity of the slice address across raw kernel access remain trusted.
The typed model does not prove Vec internals or replace the separate
[pool return proof](../crates/ritsu/proofs/pooled_recovery.rs).

[Recovery progress](../crates/verus-async/temporal/recovery.rs) checks
the actual countdown after consumption of the first marker. Under fair
scanning the owner leaves the five-scan interval. This can happen early
for a terminal observation. Releasing a payload also needs a terminal
arrival and service of its finite CQ prefix. If both drains and the data
CQE disappear there is no unconditional termination guarantee.

### Returning a disconnected pool loan

[Loan recovery](../crates/ritsu/proofs/pooled_recovery.rs) carries the
pool handle with the initialized Vec. Only an entered read can modify
its visible prefix. Without a witness the modeled header permission
retains the handle and modified bytes. Neither cache, waiters nor free
credits change. A withdrawn or retired loan adds exactly one zeroed
entry and publishes one credit or a waiter grant. The header allocation
models the owner and does not describe the physical Flight layout.

[Batch retirement](../crates/ritsu/proofs/drain_batch.rs) shares the
production scan and the physical count specification used by the
monitor. A missing drain leaves all slots untouched. A confirmed drain
empties the prefix and counts exactly its previously occupied slots in
one pass. Release callback effects, unwinding, stable addresses and
the kernel's ordering of IO_DRAIN remain separate obligations.

The same client checks the cut for an unentered ring and the loop
returning the unsubmitted suffix. A malformed pending count on an
entered ring conservatively retains all slots. The production completion
lookup bounds the candidate index by its slice, rejects an empty slot
and requires an exact generation match. Its postcondition updates one
slot or leaves the whole slice unchanged. A control that authorizes a
slot by its index alone fails that postcondition. Tests enumerate every
occupancy mask for eight slots across both enter states and valid and
malformed pending counts. Strict kernel coverage is tracked separately.

The composed batch check scans arbitrary sequences of early and late
tokens and applies both retirement passes. The exact retained set is
the entered prefix minus matching completions, or empty after a valid
full drain. The proof assumes the marker observation, tag accessor and
exclusive slice correspond to the owner. It does not prove the effects
of a callback that receives a removed slot.

The recovery loop reuses the local outstanding count after withdrawal.
The shared prefix scan agrees with this count on emptiness once the
suffix is clear. Reporting the count does not delegate any decision to
a monitor. The [temporal client](../crates/verus-async/temporal/recovery.rs)
projects one occupied slot in an arbitrary batch onto the visible event
rank. A matching data CQE or confirmed drain clears it. Other completions
leave that slot intact. A mutation withholding confirmed drain cleanup
fails the zero-rank postcondition.

[Fault endurance](soak.md#repeated-fault-timing) completed 34,788 forced
double losses on f673b544, including 17,394 simulated thread creation
failures with synchronous recovery. The test checks the original buffer
address and a later overwrite to detect replay. The measured maximum
is not a recovery deadline.

### Diagnosing a stalled reaper

Use `Recovery::details()` for one synchronized observation of the
existing status, number of live slots at failure, number quarantined
after tail withdrawal, recovery owner, completed periodic scans and
backup drain publication. No new observer retains a descriptor or
buffer. The owner is absent before handoff or if synchronous polling
settles the batch. It distinguishes a dedicated thread, failed spawn
with its error kind and a returned handoff. A queued backup need not
have entered the kernel. The scan counter saturates and cannot authorize
retirement. The counter and sticky backup flag share their implementation
with the retirement proof. Thread selection and mutex exclusion are
checked by tests and remain outside that proof.

### Weak gate to transfer

[File admission](../crates/verus-memory/irc11/file_cas.rs) executes
an acquire load and a strong compare-exchange using the production
orders. Under a dense single-gate history a winning update extends
the frontier and carries the prior publication into the new view.
The client checks the same transfer code used in the blocking and
native drivers. Cancellation and empty input return the same owner,
and a read or write requires a winning start. Finish and loss are
then the only legal state changes.

The request owner and cancelling observer are the only actors at
this cut. A failed comparison leaves the request intact. A separate
lemma uses the actual failed observation relation to show that the
only possible conflicting phase is cancellation. The pinned wrapper
does not provide this relation on its returned byte. Neither the
scheduler's handoff nor OS effects follow from this check.

[Reply publication](../crates/verus-memory/irc11/file_reply.rs)
extends this cut to a backend that has returned a terminal result.
The driver observes its installed phase, publishes the finish with
AcqRel and routes the checked pair to the observer or disposer.
A typed allocation witness travels with the bytes and is reclaimed
exactly once in the client, including on a retry. The witness models
the owner, not the kernel address or the allocator inside Vec.

The proof retains an unpublished result for the wrapper's conservative
failure branch. Rust expects a successful terminal CAS. The separate
no_terminal_miss lemma rules out a conflicting byte under the actual
strong-CAS observation relation and exclusive terminal authority.
This gap still matters for an unconditional refinement claim.

[Disconnected flight](../crates/verus-memory/irc11/file_quarantine.rs)
uses the production tag generator and the [same CQ history](../crates/ritsu/proofs/support/completions.rs)
as the raw allocation proof. A successful loss CAS advances a started
request to phase four. It grants no right to read the payload. The
reaper must still observe the exact generation and slot or a successful
armed drain covering the frozen prefix. A scan with no such observation
returns the original typed pointer and its unique permission for the
next scan. The proof does not derive the arm from Linux, model DMA or
guarantee that any terminal event will arrive.

The disconnected client can process an arbitrary finite sequence
of reaper passes. Each pass records a depth observation before that
pass's CQEs. The production marker transition runs at each boundary.
Only a previously queued marker observed consumed can authorize the
drain path. Later observations cannot retroactively enable an earlier
CQE. A malformed depth disables a queued marker. If no pass justifies
retirement, the exact original loan survives. These results assume
truthful observations and the frozen batch cut. They do not predict
kernel progress or guarantee successful marker submission.

[Repeated four-lane recovery](soak.md#repeated-fault-timing) exercised
34,780 writes with missing data and first-drain notifications after
the single-pass change. The 207 ms wave p99 includes the selected
recovery policy. The maximum does not establish a bound for other hosts
or a permanently stalled kernel.

### Nonempty request through raw release

[The common flight client](../crates/ritsu/proofs/support/flight.rs)
pairs the typed raw allocation with its layout, provenance, initialized
contents and deallocation right. Both the sequential and weak checks
use the same allocation and release operations. The weak frozen_request
client copies an initialized extent to this witness, carries it through
the real admission and transfer decisions, models an arbitrary read
image or unchanged write, then runs the disconnect CAS and scan loop.
Only a qualifying event yields bytes and consumes the allocation.
A failed admission retains the original contents. A later failure
retains the post-operation image and both permissions.

This covers one submitted slot of nonzero size. The array witnesses
the storage rather than the allocation inside Vec. The client assumes
the supplied SQ depths, CQEs, exclusive driver and kernel image. It
does not verify DMA, the file descriptor table, the real allocator or
the timing of kernel access.

### Active batch accounting

The live CQ path charges the batch counter immediately after a
full-generation claim. Only the extracted flight can return a result.
A duplicate, empty or foreign completion leaves the counter unchanged
and transfers the owner into recovery. A negative result still consumes
one live credit. The [batch client](../crates/ritsu/proofs/drain_batch.rs)
relates the exact count to occupied slots and proves that a zero count
means no live slot remains. This assumes the initial count equals the
number of prepared slots. It does not assume a CQE ordering.

### Pool publication boundary

The [weak pool client](../crates/verus-memory/irc11/file_pool.rs)
carries a non-Copy permit and dirty allocation through the loss CAS
and repeated scans. If still pending it returns both rights and leaves
the cache unchanged. On observed retirement the common cache_return
body zeroes every byte and pushes the allocation before the caller
can publish the recovered permit. The pinned weak toolchain lacks the
BTreeMap invariant used by the sequential proof. The latter continues
from this cut through waiter selection. A single proof covering the
actual inventory lock and wake dispatch remains open.

The descriptor pressure fixture runs in a child with a soft limit of
64 open descriptors. It fills the table after a real submission,
checks that duplication reports EMFILE, then forces local fallback
with the data CQE and first drain hidden. It checks the exact flight
descriptor has closed and duplication succeeds before releasing the
filler files. Restricted hosts may exercise only the child limit.
Strict CI requires the kernel path.

[Credit accounting](../crates/verus-memory/irc11/file_credit.rs)
uses the same release decision as the FIFO semaphore. Given its
eligible head, the owner either transfers exactly that ticket with
the cleared entry or adds a free credit. A pending flight changes
neither the inventory nor the ticket. The SC client still supplies
the head selection and the timing of mutex exclusion remains trusted.

[Strict Linux on bf320eb6](https://github.com/mkusaka/ritsu/actions/runs/51999603589/job/160776471831)
passed all 76 selected tests, including the descriptor-exhaustion
child in 213 ms. In the separate four-lane single-loss measurement,
32 samples with a reaper had p50 105,817 µs and maximum 106,697 µs.
With simulated reaper creation denial the 32 samples had p50 105,675 µs
and maximum 106,154 µs. The process descriptor limit was real. The
test does not reproduce system-wide memory pressure or thread exhaustion.

### Staging storage and completion slots

With Staging::OnDemand the owner starts with an empty deque and vector. It swaps the deque
with the inbox and reserves room for the detached requests before
preparing any flight. Both buffers retain capacity between rounds.
A larger burst can therefore trigger growth under the channel lock on
the producer side, or while staging or refilling on the owner side. Growth
moves flight metadata, never the separate byte allocation addressed by the SQ.
The configured admission bound and kernel ring depth are unchanged.

For the initial dense wave, `stage_one` assigns a tag using the compacted
length. A cancellation leaves that length unchanged. The
[recovery client](../crates/ritsu/proofs/drain_batch.rs) composes the
last preparation with the frozen submission cut, both completion scans
and the drain witness. The callback contract binds an admitted payload
to the assigned tag. The proof assumes this contract and successful
reservation. It does not verify allocation failure or the kernel.
The [six-lane run](soak.md#delayed-dispatch-alongside-notification-loss)
predates this staging change.

### Active receipt and replay

The [batch client](../crates/ritsu/proofs/drain_batch.rs) couples a
successful claim to raw payload read and deallocation. An arbitrary
receipt spends one unit of debt only on a matching live slot. Repeating
it leaves both debt and the array unchanged. A separate composition
prepares the last write into an arbitrary compacted prefix, derives
initial debt from that prefix, then delivers the last write first.
Every earlier slot keeps its initialized bytes and deallocation right.
The ring control substitutes a different token on replay. The client
assumes the preparation callback establishes the tag and storage
relation and that the actual kernel stopped accessing completed bytes.
It models an allocated owner, not the system allocator or the kernel.

### Ring startup comparison

[Initial samples](../perf/ring-start.csv) cover driver creation,
optional 4 KiB reads with byte validation, and shutdown through join.
The region counts Rust allocator traffic, excluding kernel mappings.
Each Linux CI run rotates case order, discards round zero for the
medians below and retains 16 rounds. The requests are submitted as a
burst, but the owner may split it across multiple batches.

| Capacity | Reads | Eager bytes | Demand bytes | Eager ns | Demand ns |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0 | 1,071 | 895 | 61,224 | 115,481.5 |
| 1 | 1 | 5,615 | 5,823 | 77,076 | 132,039.5 |
| 32 | 0 | 6,527 | 895 | 53,717.5 | 106,535 |
| 32 | 1 | 11,071 | 5,823 | 79,766 | 137,083.5 |
| 32 | 32 | 142,335 | 140,911 | 161,821.5 | 215,259.5 |
| 256 | 0 | 45,951 | 895 | 61,136 | 113,638.5 |
| 256 | 1 | 50,495 | 5,823 | 81,252 | 150,296 |

[The eager run](https://github.com/mkusaka/ritsu/actions/runs/52001038669/job/160781094362)
and [the demand run](https://github.com/mkusaka/ritsu/actions/runs/52001757337/job/160783415141)
used separate runner allocations. Idle allocations fell from 16 to 14.
At capacity one a single read cost 208 extra bytes. The burst had six
median reallocations instead of two. The second run took longer even
at idle. Treat the timing difference as unresolved until compared
on the same host. The follow-up reserves exactly one flight on the
first singleton. Its initial control changed only initial vector
and deque capacity in a disposable source copy.

### Delayed prefix with a queued suffix

The native partial-submission test now also withholds the first
completed write until the first reaper scan, leaving a second write
unentered. It overwrites both bytes before recovery and checks that
neither write replays. Both reaper creation and injected spawn failure
must retire the first slot by its actual CQE, return the second slot
unsubmitted and leave both drain indicators clear. If a prefix CQE
never arrives while a data SQE remains queued, there is no safe drain
submission on that ring. Storage must stay unavailable in this case.

### Staging policy decision

[The same-host check](https://github.com/mkusaka/ritsu/actions/runs/52002500511/job/160785809926)
ran demand, eager, eager and demand in that order. The [raw samples](../perf/ring-pair.csv)
retain round zero. The medians exclude that warmup in each block.
A single read took 5,535 bytes at all capacities on demand, below the
eager range of 5,615 to 50,495. The 32-read burst took 184,328 ns on
demand versus 165,584.5 ns eager, with six versus two reallocations.
Both block pairs favored eager staging. This small startup sample does
not measure sustained throughput.

Keep eager allocation for Driver::new and Driver::with_stall_timeout.
Use Driver::with_staging(capacity, timeout, Staging::OnDemand) when
a large admission bound and sparse use justify the growth cost.
The same-binary comparison in `bash scripts/ring-start.sh` alternates
policy order for 32 measured rounds after warmup. Neither policy
changes the kernel depth, owner count or recovery protocol.

[The alternating run](https://github.com/mkusaka/ritsu/actions/runs/52003246253/job/160788207660)
on 0941a656 used one release binary. The [raw samples](../perf/ring-alternating.csv)
include round zero. Median times across 32 measured rounds for a
32-read burst were 150,378 ns eager and 152,330.5 ns on demand. The
1.3% difference is much smaller than the earlier 11.3%. Neither is a
stable estimate of a general speed advantage. The median reallocation
counts were three and six. Capacity 256 idle bytes were 45,959 and
903 respectively. Eager remains the compatibility default.

### Asynchronous drain

Polling Driver::drain closes admission for every handle. The listener
registers under the owner-exit lock. The exiting worker publishes its
result and detaches the event there, then notifies without holding that
lock. An observer arriving later reads the stored result. A second
wait covers outstanding recovery, including a reaper running after
the owner loop returned. Cancellation removes only that caller's wait.

A successful return is distinct from joining the OS thread. Call
shutdown to join it and obtain the original I/O error. A failed owner
reports its error kind and unwind reports Other. A caller on the ring
thread gets WouldBlock. An owner panic may leave quarantined storage
without a terminal witness. Timeout is never evidence for reusing
storage. The [owner-exit client](../crates/ritsu/proofs/owner_exit.rs)
checks enrollment, result stability and one event handoff. Mutex
exclusion, callback execution and Rust unwind remain trusted.

The [concurrent pressure run](soak.md#sustained-descriptor-exhaustion)
covered 8,721 EMFILE recoveries alongside 52,266 lost or delayed
completion requests. Both processes returned to baseline descriptors
and threads. There is no guarantee for a permanently lost prefix with
a nonempty submission queue.

### Reentrant retirement

The asynchronous drain checks the calling thread on every poll.
The recovery owner installs its thread identity under the status
lock before processing any late buffer returns. A request to drain
from that thread while any flight is unresolved returns WouldBlock.
A terminal count permits the reaper to observe the completed result.
The ring worker itself remains excluded. Blocking file workers use
the same per-poll guard. A migrated waiter can therefore fail after
an earlier poll already closed admission. Its registration is dropped
without returning a loan or overwriting the exit result.

The shared decision in the owner-exit proof uses trusted thread
identity comparisons and the published unresolved count. Miri drives
a real pooled waiter from synthetic completion and drain retirement,
and exercises listener migration. The raw monitor remains observational.
Do not synchronously wait on it from the callback publishing its result.

The [paired retirement client](../crates/ritsu/proofs/flight_descriptor.rs)
freezes a descriptor permission with a pool loan in one typed allocation
at the post-syscall boundary. Missing witnesses retain both rights and
leave the cache, permit count and waiter map unchanged. A withdrawn
suffix, exact data CQE or confirmed drain allows extraction, descriptor
release and cleared storage return. A mutation that retires unresolved
pairs is rejected. The production drain now calls the same descriptor
release helper used by normal completion. The proof models File::drop
with a linear permission and the owner with typed memory. Both ordinary completion and drain share the verified
ManuallyDrop constructor and extraction with this client. A reversed
completion control fails if a peer descriptor permission is consumed.
The proof uses the vstd view of ManuallyDrop. Calling extraction only
at the intended sites, actual OS descriptors and delivery of valid
kernel events remain trusted.

### Limiting replacement rings

Share a RingBudget among all native drivers that must compete for the
same capacity. RingBudget::open reserves the full requested depth before
setup. A failed setup refunds it. Insufficient capacity returns WouldBlock
without opening a ring. RingBudget::available is a snapshot. A successful
reservation is the only authority to use the capacity.

A reservation stays charged until the owner exits normally or with an
I/O error and recovery has no unresolved flight. Either condition may
arrive first. A retained monitor or closed handle does not keep a settled
charge. An indefinitely stalled operation, a lost terminal witness or
an unwinding owner can permanently reduce available capacity. Exhaustion
is deliberate backpressure. It does not authorize a retry of a write
with an unknown outcome. The ceiling counts request slots for participants
only. It does not bound bytes per request, nonparticipating drivers or
buffers already returned to callers. Use a fixed pool to limit loan sizes.

The [shared slot accounting](../crates/ritsu/proofs/ring_budget.rs)
checks debit, refund, exact-once release and a competing reservation.
Loom interleaves a replacement with owner exit and the last completion.
Miri exercises lost witnesses, setup errors, unwind and concurrent release.
The actual mutex, driver start handshake, OS and recovery reports are
trusted at this boundary.

The [batch projection](../crates/ritsu/proofs/ring_settlement.rs)
connects the production outstanding scan to that accounting. Any occupied
slot prevents a refund. This assumes the scan is the one used by the
owner under exclusive access. The mixed-loss fixture holds the reaper
behind a gate while three completions are missing and the other five
have been processed. It checks that replacement is refused before release
and succeeds once the terminal drain is observed.

The [framed retirement proof](../crates/ritsu/proofs/flight_settlement.rs)
places a selected descriptor and loan back into their actual index if
neither withdrawal nor a terminal witness permits release. Otherwise
it returns cleared storage. The exact outstanding scan runs over the
whole reconstructed frame. Every peer retains its original permission.
Even after owner exit, any live peer prevents a refund. A control hides
the peers only after successful retirement of the selected position.
The proof assumes exclusive observation, a faithful peer snapshot and
an accurate exit flag. It does not establish delivery by the kernel or
prove that all earlier peer histories produced this snapshot.

### Marker enter permission

The shared advance_marker function reads the pending count before a
possible enter and obtains the new count from the callback. The callback
has a Verus precondition only for Queued with exactly one pending SQE.
An error result from enter cannot substitute for observing the new head.
A mutation entering unconditionally fails the call precondition. The
existing empty-SQ check at marker insertion is essential. Linux must
still report accurate SQ depth and obey the single-submitter contract.

The shared settlement body now converts a missing report to the normal
zero-work case and consumes a charge through a single refund callback.
The Verus caller links the callback to the checked slot addition. Loom
uses the same body with a competing reservation and separate exit and
retirement threads. Two controls suppress a refund or collapse a live
report to zero. This still assumes a faithful report and that an owner
entering recovery publishes the first report before normal exit.

### Replacement retry

The backup_step callback receives Absent only on the countdown edge
from one to zero. Queued retries the same SQE. Neither a failed push at
zero nor an armed backup can request a new NOP. The verifier checks
this callback contract, and Loom carries a queued retry through a race
with late data. Kernel head movement still belongs to the ring adapter.

The double-loss and descriptor exhaustion fixtures now inject an
interrupted enter before submitting the backup. Five scans trigger
the replacement, one retries the unconsumed SQE, and at least one more
must observe its CQE. The direct preflight checks the observed SQ depth
and that a loan cannot return while the replacement is only queued.

### Repeated recovery reports

The [prefix client](../crates/ritsu/proofs/ring_prefix.rs) applies the
shared slot reservation, settlement and refund operations to finite
observations in status-lock order. Equal counts represent repeated
scans. Late completions can reduce the count after exit. The callback
can run at most once, only after normal exit with no live report. Owner
unwind keeps the reservation even when a later scan reaches zero.

The client stops before an increasing count, excess depth, repeated
exit or the first recovery report after normal exit. Those constraints
are premises about the owner and monitor. It does not prove that the
mutex order has these properties or that the kernel will make progress.
The [paired native run](soak.md#paired-recovery-with-interrupted-backup-submission)
exercises both recovery modes. CI replays the archived summary records.

The [source check](../scripts/ring-prefix-cuts.py) compares the real
status mutex scopes, publication and settlement order, unwind exclusion,
pending-count field and refund callback. It rejects six mutations.
[The budget test](../crates/ritsu/src/uring/budget.rs) places owner
exit at seven positions among repeated live and terminal observations.
It reuses the credit and delivers a late terminal report while a second
reservation is still held. These checks do not establish report fidelity.

### Report fidelity across a retirement interval

For two snapshots of the same failed batch, the settlement client checks
that every surviving slot retaining its original value implies a
nonincreasing count. The production scan runs on both slices. The charge
must be absent exactly when normal exit was observed and the second
snapshot is empty. A negative control republishes the old count. Three
owner source controls guard the initial report, the scan after draining
visible completions and the deferred publication.

The verifier takes the snapshot relation as a premise. It does not
derive exclusive access from the kernel or identify a slot's contents
with a particular kernel address. This check concerns the same batch,
including unchanged snapshots, and excludes owner unwind.

### Frozen batch to capacity refund

The [combined client](../crates/ritsu/proofs/drain_batch.rs) derives the
surviving-slot relation for the rescan above. It starts from an equal
snapshot, computes the consumed cut, applies early completions, returns
the unentered suffix and processes late completions before bulk retirement.
The same late CQEs supply both the data tags and the successful drain
witness. The temporary tag vector belongs only to the proof harness.
Production scans the CQ in place. Data tags must exclude the reserved
marker, including at slot 255 where their low byte can coincide.

For normal exit, the charge is refunded exactly when every originally
live slot was outside the consumed prefix, had a matching receipt or was
covered by a drain. A drain requires an empty frozen SQ, a queued marker
observed consumed and a successful marker CQE. The client covers one
such observation interval. It assumes the snapshot, SQ depths, callback
contracts, tag generation and kernel ordering. It does not derive the
history from a raw ring mapping or guarantee progress on permanent loss.

[Three controls](https://github.com/mkusaka/ritsu/actions/runs/52037995627/job/160899874190)
reject unconditional refund at exit, interpreting a failed marker as
success and replacing a late data tag with the reserved marker. The
[source check](../scripts/ring-prefix-cuts.py) now covers the cut, the
submission boundary, both completion paths, suffix disposal and drain
retirement in addition to accounting. It rejects twenty-four mutations.

### Repeated reaper windows

The reaper_windows client starts with the consumed prefix after suffix
withdrawal. Each window supplies the armed observation and visible CQEs.
The same slot array passes through all claim and retirement steps.
Each surviving entry must be the original entry without a matching
receipt or eligible drain. The charge is released only after exit with
no survivors. A partial frozen submission cannot be retired by a marker.

The verifier uses a no-op disposal callback to isolate slot ownership.
It assumes the armed observation, CQE provenance and previous snapshot.
This does not guarantee recovery if evidence never arrives or prove
kernel pointer release. See the separate marker and transfer checks above.

The freeze_to_exit client derives the reaper input from the original
slots. It processes early tags and returns the suffix once, then uses
that same array throughout the later windows. Already empty positions
cannot acquire new entries. The last scan settles against the initial
snapshot. Even a completely empty scan cannot refund a ring whose
owner has not exited. The negative control substitutes an early exit.

The worker maps borrowed CQ entries to tag/result pairs lazily in
reap_visible. The production reap_window and the Verus marker scan
share observe_marker. A successful armed marker stays confirmed through
the rest of that window. Data dispatch still runs for later non-marker
entries before bulk retirement. The synthetic boundary test exercises
a stale generation, an error, a good marker followed by a failed one,
duplicate data and replay on the same detached slots. The iterator,
test fault injection and actual CQ load ordering remain outside Verus.

The repeated-window proof now consumes the event stream once per
window in dispatch_window. The tag sequence is ghost state. A skipped
event must have the reserved tag. Every other event reaches claim_batch
even if a prior event confirmed the drain. The slot invariant holds at
each event boundary before bulk disposal. The source check rejects
gating complete on accumulated confirmation. The verifier control
confuses the current marker decision with that accumulated state.
The result callback and its effects remain outside the slot invariant.

The verifier counts successful data claims across a single window.
A stale token or replay contributes zero. At each window boundary,
the number of claims plus the exact return value of retire_prefix
plus surviving entries equals the initial live count for that window.
This check uses the production drain count and a proof-client receipt
counter. It does not add a second counter to the hot path. A mutation
reports data claims again as drained slots and must fail conservation.

### Disconnected write allocations

The disconnected_window client instantiates both dispatch_window
and retire_prefix with a callback consuming the raw PointsTo and
Dealloc permissions. The first callback handles a unique data claim.
The second handles only survivors after a successful armed marker.
Slots that survive either operation still own the original image and
allocation. The proof checks the sum of receipts, bulk releases and
survivors, with no disjointness assumption on the CQE sequence.
The verifier must reject a release based on arming alone.

This client handles one scan of the frozen write prefix. Its inputs
supply the original batch size, observed SQ depths, push result and
completion tokens. The client derives arming through can_fence and
marker_state. Kernel observations, token provenance and the kernel's
promise not to modify the submitted write image are assumed.
It checks allocation rights in the Verus raw
memory client, not Linux DMA, File drop, the actual Vec allocator
or callback unwinding. The generic multi-window history uses a no-op callback. A separate
write-specific history carries allocation rights.

The source guard also fixes the order of observer withdrawal before
handoff, failure fallback on a rejected send or spawn, result decoding
and descriptor release before waking a disconnected pool waiter.
Mutation controls remove each fallback independently. They protect
the projection against source drift without proving channel delivery.

### Finite prefix before a terminal window

The [recovery client](../crates/verus-async/temporal/recovery.rs)
applies reaper_progress with one consume action per scan. Given a
finite history containing a matching tag or successful armed marker,
first_covered chooses the earliest such window for the selected slot.
project_disconnected_scan checks the head observation against the SQ
cut and invokes the raw write client. A nonterminal scan preserves
the permission and shortens the remaining distance by one. At distance
zero the entry disappears. The control predicts release one scan early.

The history supplies a future witness. This assumes eventual terminal
evidence, preservation of CQ order and weakly fair local service.
Missing evidence still permits indefinite retention. The projection
does not derive those premises from kernel behavior or schedule fairness.

### Write history through replacement capacity

disconnected_history starts at the consumed prefix and keeps one
allocation permission per live write across a vector of CQ windows.
An interrupted entry can leave the original marker queued. An armed
marker remains armed, including when a later SQ observation is nonzero.
Each window invokes disconnected_window with the original permit to
fence and effective depth. The accumulated release count plus live
entries stays constant. Each survivor retains its original payload.

The final scan borrows the same array for the outstanding count and
settles the reservation with the observed owner exit. No second array
of allocation rights is required. A mutation treats scanning as exit.
The original push decision, acquired depths and authentic events are
inputs. After each window the shared outstanding scan determines whether to
advance the backup drain. Only unresolved scans with an armed primary
consume one of five ticks. The zero transition allows one fresh attempt.
An interrupted backup can retry its enter without recharging the counter.
The secondary marker never independently authorizes bulk release.
Backup push acceptance and the SQ depth on return are observations.
A control charges two ticks on the first armed scan.

### Returning a loan to the oldest observer

The cache publication contract now carries the selected key and
observer through pooled_loss, dropped_read and descriptor retirement.
An empty queue gains a free credit. Otherwise the minimum key leaves
the map, its exact callback accompanies the credit and all other
registrations survive. Without terminal evidence the original queue,
free count and cache stay unchanged. A control discards the returned
observer after the descriptor has been reclaimed. This checks selection
and transfer up to the callback boundary. Invocation and repoll are
separate progress obligations.

The return_then_cancel client checks an immediate cancellation of the
selected ticket. The detached first observer stays with the returner.
The next oldest waiter receives the same credit or the count rises by
one if nobody remains. No second buffer enters the cache. A transfer
test drops the first future synchronously from its wake callback,
polls a third waiter ahead of the second and checks both the original
aligned address and the cleared bytes. This trace exercises reentry
after unlock. Arbitrary intervening changes require the separate
inventory invariant.

### Caller deadlines after owner exit

The mixed loss test pauses the reaper with three unresolved loans.
Three outer deadlines expire. The five delivered buffers can return
to the pool, but the full ring reservation remains unavailable.
A first drain stays registered throughout all three deadlines.
After the gate opens both that drain and a fresh one see the original owner error
and all eight buffers and admission units can be reused.

The suspended_deadlines client takes a stable live array by reference.
It enrolls, refreshes and cancels one monitor ticket per elapsed wait,
recovers its callback permission, and checks the outstanding charge
before another scan. This covers arbitrary finite repetitions while
the drainer is paused. It assumes elapsed timer polls, one persistent
peer and the owner's published exit. Every expiry must leave exactly the
first callback in the map. A terminal next scan detaches the batch and
recovers that exact callback despite a stale cancellation. With more
loans outstanding, the first caller can instead leave independently.
The native case checks actual wake delivery. The proof ends at callback
ownership. It gives no
deadline for kernel recovery or synchronous shutdown.

### Reentrant retirement delivery

The [strict Linux run](https://github.com/mkusaka/ritsu/actions/runs/52059517046/job/160969056070)
passed 183 tests including the mixed owner loss with a retained waiter
and three elapsed deadlines. This precedes the callback panic regression.

The [delivery client](../crates/ritsu/proofs/retirement_delivery.rs)
uses two registrations, two callback permissions and a zero outstanding
scan. It checks the invocation receipt for each payload even if the
first callback reports a fault and a stale cancellation targets the
second. It assumes a stable terminal report and a total invocation
adapter. Source guards check the lock scope, batch transfer and isolated
invocations. The interpreter test reenters the real monitor and checks
both terminal reads outside the panic handler. Unwinding itself and
scheduling after notification are outside this proof.

The finite batch client `deliver_batch` covers arbitrary detached FIFO maps,
including unpolled entries. It uses the production selection step. The
remaining domain shrinks by one on every call. The receipt map has exactly
the original domain and associates each registered callback with an allowed
result even after a contained fault. An unpolled ticket has an empty receipt.
The recursive client describes a traversal, not the runtime's stack usage.
It starts after detachment and assumes the zero report and total callback
adapter. The two-listener client separately checks physical pointer extraction.

The `scan_delivery` client composes the slot count, detach and finite
traversal. A nonzero slot count preserves the live map and produces no
receipts. A zero count empties the live map and returns all receipts. The
slot slice is stable during the scan. The proof does not establish that
kernel completions populate that slice faithfully.

The monitor regressions replace 32 registrations before three partial
reports, cancel a subset and contain callback panics. Another schedule
pauses the first wake after detach. While paused, the test drops the
second future and repeats the zero report. Resuming the first callback
with a panic must still deliver the detached peer once. These cases
exercise the real head and B-tree value iteration. The proof uses
repeated minimum selection as the abstract traversal and trusts that
the standard iterator visits every remaining value in order.

### Capacity seen from a retirement callback

The combined scan uses the same outstanding count for settlement and
notification. The budget's release step runs first under the status lock.
With a live slot the map and credit stay unchanged. With no slots the
listener batch detaches, but the charge is refunded only if exit was
observed. The proof frames independent reservations. It does not assume
a callback is guaranteed to win a reservation against competing openers.

The [native and Miri checks](https://github.com/mkusaka/ritsu/actions/runs/52073178674/job/161012461411)
hold one unrelated unit, then try to reserve three units inside the
notification itself. With no competing opener, only the exit-first case
permits replacement there. A second terminal report cannot refund the new
reservation. A negative proof control treats notification as exit.

### Synchronous replacement attempts

A finite detached batch can be checked with the existing selector,
settlement and reservation steps. Each polled entry can observe exit,
reserve slots, then roll back failed setup or retain the reservation.
The old ring exits by the end of this history. The conservation claim
frames unrelated reservations. It assumes terminal status, serialized
budget operations and a return from each callback. Driver setup and
native kernel termination are outside the proof.

The [production step check](https://github.com/mkusaka/ritsu/actions/runs/52082539389)
loads the reservation, release and settlement code directly as a Rust module.
The driver, Loom and Verus share that file. The allocator and the lock
remain external. The [composed scan](https://github.com/mkusaka/ritsu/actions/runs/52081540957)
keeps all listeners and the old charge intact if any flight remains.
After the last flight, a callback that runs before exit cannot spend the
old charge. With the eventual exit assumption the final free slots and
retained new reservations equal the initial free slots plus the old charge.
Attempts with failed setup refund only what they took. The controls reject
a premature release, ignoring a live report, losing a refund or charging
a replacement twice.

The [five-callback test](https://github.com/mkusaka/ritsu/actions/runs/52081144973)
keeps a separate reservation live, observes exit in the second callback
and panics after rolling back its replacement. Later observers split the
available capacity. A repeated terminal report cannot return it again.
This exercises actual status locks and guarded delivery under nextest and
Miri with synthetic completion and setup outcomes.

### Native completion boundary

The driver and proof roots import the same
[frozen pair and result conversion](../crates/ritsu/src/flight_pair.rs).
Freezing retains the descriptor and non-copy buffer together. Extraction
returns the original pair. For a valid claim a nonnegative signed status
preserves the exact byte count. The driver still checks that count against
the initialized buffer. A negative status becomes a positive OS error
number, saturating at the largest signed value for the minimum input.
The [control](../scripts/ring-control.sh) replaces successful counts with
zero and requires the postcondition to fail.

The [source checks](../scripts/ring-prefix-cuts.py) cover preparation,
opcode construction, token routing and active completion. They detect
changes to these call sites. They do not verify the external SQ push,
the OS error adapter, file destruction, kernel memory access or CQE
authenticity. The Miri replay opens /dev/null with isolation disabled
and injects completions without submitting to the kernel.

### Refill and the frozen journal

[Refill](../crates/ritsu/src/uring/refill.rs) keeps a sparse array of flights.
The initial dense staging proofs below still apply before the first refill.
The shared [install and withdrawal](../crates/ritsu/src/active_count.rs)
bodies check the vacancy, credit increment, appended index and exact set
removed on failure. `refill_generation` rejects a stale receipt after reuse.
`typed_start` and `typed_failure` in [active_descriptor](../crates/ritsu/proofs/active_descriptor.rs)
carry the descriptor and buffer rights through reuse, and preserve both
prior generations and the consumed part of the new wave. See the
[coverage limits](proof-coverage.md#file-ring-refill) and [Linux comparison](#refill-comparison).

### Active window and recovery

[Active prefix](../crates/ritsu/proofs/active_prefix.rs) tracks the
sequence of payloads released before the first invalid or duplicate tag.
Each successful receipt consumes a unique live entry and one unit of the
outstanding count. The negative control drops a previous result at the
first invalid tag and must fail count conservation. The composition
passes the same partially consumed slot array to disconnected recovery.
Survivors retain their original rights and exclude every delivered tag.
A complete refund requires both owner exit and an empty array.

The executable proof uses a vector to record delivery order. Production
streams each result through the callback in active_window. Source checks
and injected completions cover that adapter. Callback behavior and the
kernel's guarantee of completed access remain assumptions.

The driver imports [claim_active](../crates/ritsu/src/active_count.rs).
Verus checks its executable body against the full generation tag, the
exact change to the slot array, and the number of occupied slots before
and after the operation. The active proof uses this same function.
A mutation bypassing the debit must fail the occupied-slot equation.
[resolve_slot](../crates/ritsu/src/flight_pair.rs) binds the signed CQE
status to the claimed value. A missing value cannot produce a status.
[Descriptor retirement](../crates/ritsu/proofs/flight_descriptor.rs)
carries that status past the consumption of the descriptor permission.

### Cached reads after the active claim change

[Paired builds](https://github.com/mkusaka/ritsu/actions/runs/52093222927)
compare 201b076b (A) with cdd1a8e6 (B) using Rust 1.100.1, release
builds in separate target directories and the same lockfile and depth
harness. Both runners used logical CPUs 0 and 1 and required native
io_uring. Each process rotated engines, discarded warmup and ran seven
rounds of 4,096 cached 4 KiB reads at each depth. Tokio and smol use
blocking tasks for these files.

| CPU and build order | Depth | Native A | Native B | Blocking B | Tokio B | smol B | Native B wave p99 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Xeon 8573C ABBA | 8 | 3231 | 3173 | 3165 | 6192 | 3028 | 34.05 µs |
| Xeon 8573C ABBA | 32 | 1889 | 1786 | 1900 | 6135 | 3763 | 70.41 µs |
| EPYC 9V45 BAAB | 8 | 3673 | 3628 | 3872 | 8376 | 3368 | 41.34 µs |
| EPYC 9V45 BAAB | 32 | 2255 | 2214 | 2440 | 10029 | 4987 | 86.57 µs |

Times are median elapsed nanoseconds per read except the last column,
which gives the median of the round-level wave p99s. Each cell covers
14 rounds in two processes. Native elapsed time decreased by 1.2% to
5.4%. Control engines varied as well. These shared hosts cannot isolate
the effect of the claim change or establish cold storage latency.
Replay the [448 samples](../perf/depth-cdd1a8e6.csv) with
`python3 perf/depth_report.py`.

### Typed descriptor replay

[Active descriptor verification](../crates/ritsu/proofs/active_descriptor.rs)
starts with two independently owned descriptors and buffer values.
The client allocates both typed headers, presents a stale generation,
fails the second operation, repeats its token with a success status and
then completes the first operation. Each accepted tag returns its own
descriptor permission, buffer and status. Rejected tags preserve the
live neighbor and cannot spend an outstanding credit. The shared claim,
status adapter and pair thaw are executable production functions. The
typed descriptor uses a linear pointer permission in place of OS close.
The witness deliberately invokes the claim function repeatedly. The
normal driver leaves that loop after the first invalid tag.

[Recovery](../crates/ritsu/proofs/active_prefix.rs) retains the full
original depth until exit and final retirement. A control that returns
one credit while reducing the charge by one conserves the sum but fails
the exact depth condition.

### Disconnection after a typed claim

[The typed client](../crates/ritsu/proofs/active_descriptor.rs) now carries
an arbitrary slot image across a normal claim and a sequence of recovery
scans. A miss leaves the image intact. A hit returns the exact descriptor,
buffer and status class, and that slot stays empty. Each remaining live
slot carries its own initialized descriptor permission.

[The scan proof](../crates/ritsu/proofs/support/drain_batch.rs) requires a
disposal callback valid for every occupied entry, including survivors of
prior windows. A late matching token and a confirmed drain both use this
callback. The typed instance thaws the header, consumes the descriptor
permission and checks the returned buffer against the original pair.
Any surviving entry is unchanged. The original depth remains charged
until both owner exit and an empty slot image. The negative control
substitutes an unconditional refund after the scan.

The callback type is copyable. The descriptor and payload permissions
move with a claimed entry. [Verus](https://github.com/mkusaka/ritsu/actions/runs/52099187348/job/161095840634)
checks the callback body, its preconditions and the scan transitions.
This is a proof client of the production token, status, thaw and refund
steps. It does not verify the kernel, the OS close operation, the complete
driver loop, Rust drop glue or eventual delivery of a completion.
