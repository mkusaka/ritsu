# TLS transport obligations

The adapter has **conditional proofs**, not an end-to-end TLS proof. Verus
checks production loops against contracts on their operations. It does not
check that the concrete implementations satisfy all those contracts. A write
accepts a prefix, not a promise of delivery after failure or stream destruction.

| Property | Production path | Evidence today | If wrong, a peer could |
| --- | --- | --- | --- |
| No clean end on truncation for nonempty reads | `Session::feed`, `take`, `steps::{more,read}`, `read_plaintext` | Poll loops proved given reader contract; async path tested, open A | Truncate a message undetected |
| No application writes before handshake completion or in clear | `handshake`, `handshake_exit`, `poll_parts`, `perform` | Completion and guarded record collection proved conditionally; async binding open B; protection assumed | Obtain confidential bytes |
| Consume ciphertext once, in order, within 18 KiB | `Receiver::{fill,poll_fill,input,consume}`, `Window` | Poll refill, async result, exact slice and cut proved; cancellation open A | Desynchronize records or cause panic |
| Return plaintext once across short reads and cancellation | `steps::{more,read}`, `read_plaintext`, `read_append` | Poll history proved; cancellation tests, open A | Repeat or suppress application data |
| Pending write accepts nothing; resume records in order across halves; one batch at a time | `poll_parts`, `output::{write,records,drain}`, `Sender::{start,poll_idle}`, `perform` | Write, drain and retained slot proved under batch and poll contracts; concrete future open C | Duplicate a request or exhaust memory |
| One shutdown request after earlier bytes, including retries | `begin_close`, `poll_shutdown`, `poll_close` | Request history proved; wire order tested, open C | Discard the tail of a response |
| Terminal failures persist for both halves | `fault::check`, `Session::{feed,writable}`, `poll_input` | Send latch and session failure decisions proved under packet and error contracts (D) | Continue a failed exchange |
| No lost wake between halves | `Wakers`, `poll_idle`, `Turn`, `Loan`, `next_read`, `read_done` | [Locked turn](#unsplit-turn) proved, bounded Loom runs, delivery open | Stall both directions |

## Production adapter links

`python3 scripts/tls-links.py` checks the three TLS observation groups in
risk order. Verus executes source-sliced decisions; separate source checks
pin the actual guard, side and call order. The adapter models receive the
foreign result as input; they do not verify a TLS implementation.

| Cut | Linked property | Still required |
| --- | --- | --- |
| Receive and packet results | Only WouldBlock becomes absent plaintext. The same session's supplied plaintext count, zero result or error is preserved; the first later fault cannot erase a returned prefix. The real poll uses its receiver, state and context, feeds before returning Ready, and stores the deferred error on that half. | FIFO plaintext and authenticated EOF from the session; actual bytes deposited and the bounded count or error from the lower operation; native guard behavior. |
| Record and flight output | Each reported write advances the cursor by its bounded count and extends the prefix without restarting. Pending retains the same boxed operation in the checked slot. The guarded write and collection use the same session, then the same moved batch and writer; flight selection rechecks the original handle after flush. | The external write accounts for its reported prefix, and the retained future remains alive. An `Unsplit` inner write that is dropped must make no unreported progress. The queue-to-Vec FIFO and the vectored acceptance count remain dependency contracts. |
| Halves and failure | The actual side goes to `poll_turn`, and the same home and side go into the loan. Source checks pin lock release before retiring and notifying; the completion footer installs the actual failure before notifying the other half. The same sender lock is used for acquisition and return. | Native mutex, Arc and destructor semantics, no unwind in the normal return cut, lawful callbacks and executor service. |

The allowance introduced in `0479f939` (256 Ki work units at 16 plaintext
bytes per credit) is checked at the completed-record decision. A completed
record charges 64 units of turn work; charged quiet records add their
length. The application read adapters end their turn at 16 Ki units
(at most 256 completed records); yielding resets turn work, not debt.
The handshake loop does not establish this same per-turn bound. Every **accepted**
quiet debit fits the allowance. A rejecting debit can leave the stored
debt above the limit, but latches failure before accepting further work.
A record that produces plaintext is credited, not rejected by this
allowance; a stream sending occasional data can still exhaust the
allowance on intervening quiet records. This is not a bound on wall
clock time or a claim about the behavior of foreign packet processing.

## Loopback release checks

The [request tests](../crates/ritsu-compat/tests/common/tls_requests.rs) use
`Connector`, `Acceptor` and `serve_requests` built from the production HTTP
sources (initially via the replay manifest; now the package's unstable feature). The 25 ALPN pairs cross absence, each
singleton and both orders. The server's first common protocol wins. Disjoint
nonempty lists produce `NoApplicationProtocol`, not a retry. If either list
is empty, no protocol is selected. The dual server maps that to HTTP/1.1;
only `h2` selects HTTP/2. An echo checks both the handler's protocol and the
client's response version and bytes. Unknown selections are setup errors.

No default changed. Generic TLS leaves ALPN to the caller. `HttpsConnector`
replaces offers with HTTP/1.1 because its client cannot drive HTTP/2.
Keeping absence compatible serves old HTTP/1.1 peers. Preferring `h2` on a
dual server moves capable clients to the experimental driver; preferring HTTP/1.1
keeps dual clients there. A strict h2 endpoint must reject absence explicitly:
an h2-only offer alone does not do that.

Decided: a client that offers both gets `h2` only when the server lists it in
`alpn_protocols`, ahead of `http/1.1` there. rustls takes the server's order, so
no code chooses. The alternative was HTTP/1.1 first for clients that offer both,
which keeps them off the experimental driver; a server still gets that by listing
`http/1.1` first.

For each offer a 500 ms server setup deadline covers silence, a continuing
one-byte trickle, missing client Finished, and a suspended server flight.
The last case holds a write after one real byte, independent of kernel buffer
size. Each produces a setup timeout, socket EOF, zero active connections,
release of the writer and config references, and a healthy echo on the sole
slot. Client timeouts cover silence, a partial reply and suspended Hello and
Finished writes. These are lifetime witnesses, not heap measurements.

After a complete body (including HTTP/2 END_STREAM), client-first and
server-first close report no failure. Server-first also requires authenticated
TLS EOF. Dropping TCP midway through a declared request body or after the
first bytes of a large response reports one failure, no forced abort and no
active request. The [drain test](../crates/ritsu-compat/tests/requests.rs)
stops both drivers with handlers active and checks both full replies and
zero live connections. These are tests, not proofs of timer or kernel service.

## Ready-path lock obligations

| Property | Production functions | Evidence today | If wrong, a peer could |
| --- | --- | --- | --- |
| Skip only an idle, available sender with no queued output or wake debt | `Shared::push`, `skip_push` | Proved from slot and queue contracts; alert and cancelled close tested | Suppress an alert or stall a request |
| Collect under admission guard even on error; start after unlock and resume later records | `output::write`, `Batch::{accept,collect}` | `write` and `first_batch` proved under FIFO contract; rejected write tested | Strand a close or reorder output |

The idle check takes the sender lock first and only tries the session lock.
With both held, an available idle sender has no suspended operation and the
clean slot has no waiter or deferred broadcast. An empty queue at this cut
makes the push a no-op, not a promise about the next cut. A failed try-lock,
queued output or a busy sender uses the original probe and retry protocol.
No callback runs under either guard. A writer starting later drives its own
records or shutdown. The sole reader pushes again after feeding packets;
if a writer has the loan, retry either acquires it or registers for its return.
Cancellation still requires a subsequent operation for progress.

On write, the loan excludes other collectors. `accept` returns its session
guard even on error. `first_batch` consumes that guard in `collect` before
starting the send. The guarded FIFO is a prefix of newly collected bytes,
including a close queued on rejection. `records` checks again after sending:
a later alert either joins that drain or is driven by the reader. On Pending
the inner registration and retained send survive loan return. A reader that
contends after the last collection still gets the return wake. These are
safety and wake-request arguments, not a proof of executor service.

## Unsplit turn

`Turn::poll` calls [poll_turn](../crates/ritsu-tls/src/stream/turn.rs) under
the lock. For either side, the borrowed slot's final value determines that
side's entry and leaves the other side intact. The step takes a present
stream only when entitled. Otherwise it installs the new waiter and takes
the holder for notification. Both paths return the displaced waiter. The
[proof](../crates/ritsu-tls/proofs/split_wake.rs) also checks five locked
steps in the same production module:

- `Turn::drop` takes its own waiter; only cancelling the entitled turn
  clears the turn and detaches the opposite waiter for notification.
- `Loan::drop` returns the exact stream, empties the loan and holder slots,
  and detaches only the opposite waiter. It reserves that side iff a wake
  was detached. The prior home slot, normally empty, is retired outside
  the lock along with the old holder.
- `next_read` returns Ready iff the sampled read epoch differs, otherwise
  stores the new paused writer. `wanted` returns Ready iff the opposite
  waiter is present, otherwise stores the new holder. Both return the
  unused or displaced waker; no old callback runs inside the exchange.
- `read_done` advances the epoch modulo 2^64 and detaches exactly the
  paused writer. Epoch equality does not distinguish 2^64 reads at once.

The five steps cannot unwind or open invariants. The proof does not check
selection of the side by the caller, taking the right lock, implicit Drop,
callback order after unlock, poisoning or eventual wake delivery. The
[controls](../scripts/gapclose-control.py) change the executable steps.

## Outer sender loan (decision 0267)

| Property | Production functions | Evidence today | If wrong, a peer could |
| --- | --- | --- | --- |
| One sender, returned even on Pending; extraction only when idle | `sending`, `push`, `Sending::drop`, `into_inner` | Ownership, restoration and extraction proved; drop tested | Stall both halves or interrupt a record |
| One opposite waiter; retry after cloning, latest registration wins | `sending`, `Sending::drop` | Arbitrary histories and both acquisitions proved | Strand a poll after cancellation |
| Failure during a loan requests one broadcast on return | `TlsReadHalf::feed`, `Sending::drop` | Deferred and immediate requests proved | Leave the writer waiting after rejection |
| No waker clone, retirement or wake inside the sender lock | `sending`, `Sending::drop`, `feed` | Callback order proved under the gate contract; reentry tested | Deadlock a synchronous callback |

[The history client](../crates/ritsu-tls/proofs/sender_history.rs) runs the
[production slot](../crates/ritsu-tls/src/stream/send_slot.rs) from construction
to exclusive extraction. The sender is an opaque owned value, not a copy of
its evolving I/O state. The slot and the two local holders contain exactly
one sender. Only a half not holding it may try to acquire. A failed probe
changes nothing; any number of returns and new acquisitions may precede
the retry. A busy retry replaces the same half's waiter. Cancellation of a
waiting poll needs no removal: the latest registration gets a possibly
redundant wake unless superseded. At every cut, registrations equal retired
plus requested wakes plus the one possible outstanding waiter. Repeated
reports of a sticky failure during a loan share one broadcast obligation.
Returning the last loan settles both counts.

`acquire`, `release` and `report` also prove the exact per-call sequence of
unlocks, clones, retirements and wake requests. The retry uses a fresh lock
observation, not the state before cloning. Restore empties both obligations
before unlock. A subsequent poll may already hold the sender at callback
time. The `push` client composes `skip_push`, `probe`, `finish_acquire`, `records`
and `release`. Contention
leaves a waiter; otherwise the returned sender includes the exact post-poll
state even on Pending. This assumes that `Batch` projects the loan's record
state and that the RAII wrapper makes those calls. The adapter, normal return of callbacks,
exclusive access to each half and Drop running on every exit are [premises](tcb.md),
not progress theorems. If an inner poll unwinds, the panic propagates but the
future is retired and subsequent sends fail. This is tested, not verified.

### Work per operation

Source counts, not timings. Start idle, no control traffic, no interruption,
one ready record yielding the requested plaintext, or one nonempty write sent
in one poll without flush. Count adapter locks as sender + session + fan-out.
Use an Arc-backed task waker; exclude the transport, executor, rustls and
internal mutex operations. `759dcead` predates the loan. Decision 0267 alone
added three locks per read (13 total). Returning the failure bit from `feed`
removed one session reacquisition by `fe8b645d`.

| Async operation | Locks at `759dcead` | At `fe8b645d` | Now | Task waker clones, all | Explicit atomics, all |
| --- | --- | --- | --- | --- | --- |
| Read | 3 + 7 + 0 = 10 | 6 + 6 + 0 = 12 | 3 + 6 + 0 = 9 | 0 | 0 |
| Write | 1 + 5 + 3 = 9 | 2 + 5 + 3 = 10 | 2 + 4 + 2 = 8 | 1 | 1 store + 4 reference updates |

Read drives `push` before each of two plaintext attempts and at input, plus
one feed that also reports failure. Each empty push saves the return lock;
buffered plaintext alone goes from 4 to 3 locks. Write checks permission,
collects three times and accepts once, sharing the middle collection lock. Register and
finish take two fan-out locks; register clears the wake hint.
The stored task waker and the fan-out Arc used to construct the inner waker
each add one increment and decrement. With a no-op task waker subtract two.
A loan adds one return lock and no clone or explicit atomic on these paths. A busy probe takes a second lock and one
clone. Failure forwarding clones the fan-out Arc, never a user waker.

An idle sender with queued control traffic costs one extra session probe
before the regular collection. The counts do not predict elapsed time.
`a_reader_sends_the_alert_without_a_writer_poll` and
`a_reader_finishes_a_cancelled_writers_close` fail if the push skips queued
or suspended output. `exhausted_tls12_keys_end_the_stream_cleanly` checks
that rejection sends the close before any reader poll.

### Warm TLS comparison

Before measuring, fix four request/reply sizes in bytes: 125/125,
125/16384, 125/1048576 and 1048576/125. Exclude the handshake and first
exchange. Flush each direction on a smooth in-memory pipe. Compare HEAD
with only `crates/ritsu-tls/src` replaced by `835c8ec0` (parent of the first
transport proof, `03b9d463`), keeping the driver, rustls and executor fixed.
Copy the old binary for the noise control. This tests the net adapter change,
including sender safety changes, not proof erasure alone or network latency.

On four x64 Actions hosts rotate the three arms for six rounds. Per cell
and host take the median of paired ratios for process CPU per exchange and
wall p99 (nearest rank within each round). Require copy/old CPU in
[0.97, 1.03] on at least three hosts or call the cell inconclusive. Require
both current/old CPU and p99 at most 1.03 on at least three such hosts
in every cell to clear the screen. Inspect noisy tails before attributing
any miss to locks. Equal work counts alone cannot establish equal latency.

```
gh workflow run dissect.yml --ref main -f group=h1cost -f only=tls -f rounds=6 -f runner=ubuntu-24.04 -f hosts='[1,2,3,4]'
```

Allow roughly 20–40 minutes excluding queue time (two release builds per
host, at most three hosts at once). This is an estimate, not a run result.

`python3 perf/baseline.py h1cost --only tls --rounds 0` checks payloads and
counts work only. Stable 1.101.0, `835c8ec0` versus `43226a12`, per warm
exchange (both endpoints):

| Cell | Adapter locks old → current | Alloc / realloc, both | Counted bytes copied, both | Socket calls, both |
| --- | ---: | ---: | ---: | ---: |
| Small | 56 → 58 | 8 / 0 | 838 | 0 |
| 16 KiB reply | 84 → 82 | 8 / 4 | 49,615 | 0 |
| Download | 1,192 → 1,078 | 149 / 4 | 3,148,963 | 0 |
| Upload | 1,192 → 1,078 | 149 / 4 | 3,148,963 | 0 |

Divide allocator and byte totals by 500, 81, 10 and 10 operations respectively.
Copies count ciphertext into and out of the pipe plus delivered plaintext,
not rustls internals. No network syscalls by construction; allocator or
executor OS activity is not counted. For locks, a separate 20-exchange
run in each temporary archive incremented a relaxed atomic on successful
`Mutex::lock` and `try_lock` in `ritsu-tls/src`, reset and sampled with the
allocator counters. This excludes the pipe and rustls locks. The small-cell
increase is consistent with returning a sender loan after each flush; simply
holding the mutex across the transport poll would lose reentrancy. No
production change on this evidence.

[Result](https://github.com/mkusaka/ritsu/actions/runs/52656867118) at `95116567`,
current/old by host (Xeon 6975P-C, EPYC 9V45, EPYC 7763, Xeon 6975P-C). All
CPU duplicates were within .992 to 1.012.

| Cell | CPU | p99 | Screen |
| --- | --- | --- | --- |
| Small | 1.074, 1.052, 1.081, 1.077 | 1.078, 1.056, 1.102, 1.048 | fails on all hosts |
| 16 KiB reply | 1.008, 1.017, .916, 1.008 | 1.032, 1.015, .932, 1.041 | CPU passes, p99 on two hosts |
| Download | .996, .997, .922, .997 | .985, .994, .924, .996 | passes |
| Upload | 1.000, 1.007, .915, .997 | 1.001, 1.011, .912, .990 | passes |

The small exchange costs about 110 to 250 ns more than 2.3 to 3.0 µs for both ends
together. The timings do not isolate individual causes.

### Small exchange decisions

| Decision | Status | Reason |
| --- | --- | --- |
| 0295 | Adopted | Borrow the returned TLS loan and detach both wakers together: six fewer moves and four fewer locks per exchange. The 16 KiB reply now clears the [screen](#small-exchange-timing); the small one still costs 4% to 9% more CPU than before the sender loan. |
| 0296 | Rejected | Do not force sender acquisition to inline or box the sender: stack copies remained with inlining, and boxing adds an allocation. |

### Small exchange work counts

On stable 1.101.0 compare the same driver with `835c8ec0` sources, `305d7092`
and the return-slot change. Predict one less fan-out lock per completion and
no move from `sending`'s return slot to a second local. Require fewer locks,
unchanged storage and payload checks, then repeat the four-host screen above
before drawing a CPU conclusion. As above, count successful locks in temporary
archives. Count entries to `poll_idle`, `register`, `finish`, `sending` and the
rustls calls with relaxed counters too. Sample around each await in
`perf/h1cost.rs`, excluding warm-up; divide each total by 40 (20 exchanges,
two directions). The smooth pipe yields once in **flush**, not write.

| Per direction | Locks old / 305d7092 / revised | `poll_idle` calls | Loans | Transport polls, all | `wants_write` / `write_tls` / `process_new_packets`, all |
| --- | --- | --- | --- | --- | --- |
| `write_all` | 9 / 9 / 8 | 3 / 2 / 2 | 0 / 1 / 1 | 1 | 4 / 1 / 0 |
| `flush` | 9 / 11 / 10 | 5 / 5 / 5 | 0 / 2 / 2 | 2 | 2 / 0 / 0 |
| `read_exact` | 10 / 9 / 9 | 3 / 0 / 0 | 0 / 0 / 0 | 1 | 3 / 0 / 1 |

The extra return locks on both flush polls outweigh the saving on read.
The idle calls removed by the earlier change did not poll the transport.
There are no empty `write_tls` calls. In all arms write, flush and read
register 1, 2 and 0 times. Each registration clones one task waker and one
fan-out Arc and clears the hint with a release store. Write drops both;
flush consumes the first task waker by waking it and drops the second, and
drops both inner wakers. The yield adds a release store and the default
`Wake::wake_by_ref` Arc clone/drop. Thus per exchange: six task clones,
four drops and two wakes, eight fan-out Arc increment/decrement pairs and
eight hint stores, excluding mutex and executor internals. No loan clones a
waker here. Completion now takes both entries at once as `wake_all` already
does. Only the loan holder registers; a concurrent wake can take the entries
first, but cannot insert one. Wake the other side and drop our own after
unlock. This saves four acquisitions per exchange: **56 / 58 / 54**.

For x86-64 Linux copy `perf/h1cost.rs` into `crates/ritsu-tls/examples/` in
each archive and run `cargo +stable rustc --locked --release --target
x86_64-unknown-linux-gnu -p ritsu-tls --example h1cost -- --emit=asm`.
The 248-byte `memcpy` sites initialize boxed transport futures (two starts
per direction), not sender loans. The original adapter lent nothing. At
`305d7092` the ready path immediately after `Shared::sending` copies five
16-byte chunks and one word to unwrap the loan. Borrowing that slot removes
six 88-byte moves (72 load/store instructions in those copy sequences, not a
net instruction count). The 80-byte sender still moves through acquisition
and restoration. Forcing inlining through the gate still left stack copies;
boxing would add an allocation. Neither is used.

On arm64 the pipe's `TlsStream` / `Shared` / `Wakers` sizes stay at
184 / 1,376 / 56 bytes from `305d7092`; the old shared value was 1,352.
No field, buffer limit or allocation changed. The small exchange still
allocates eight times with no reallocations and counts 838 payload and pipe
bytes. One 500-exchange run reported 4,003 rather than 4,000 allocations
for the revised arm; the repeat and four instrumented runs gave 4,000.
The three extra process-wide allocations are unexplained. These are work
counts, not evidence that the timing gap has closed.

### Small exchange timing

[Result](https://github.com/mkusaka/ritsu/actions/runs/52663652829) at `a8df1ac0` with the same arms
and rules as the [warm comparison](#warm-tls-comparison), current/old by host
(Xeon 6975P-C, EPYC 9V74, Xeon 6975P-C, Xeon 6975P-C). All CPU duplicates
were within .992 to 1.006.

| Cell | CPU | p99 | Screen |
| --- | --- | --- | --- |
| Small | 1.043, 1.091, 1.057, 1.050 | 1.056, 1.100, 1.005, 1.059 | fails on all hosts |
| 16 KiB reply | 1.006, 1.015, 1.004, 1.003 | 1.041, 1.012, 1.022, 1.030 | passes on three hosts |
| Download | 1.001, .997, .998, .996 | 1.015, .962, .995, 1.001 | passes |
| Upload | 1.000, 1.003, 1.001, 1.000 | .995, .996, 1.002, 1.000 | passes |

The two runs used different hosts, so their difference is not a paired
measurement of this change. The small cell has no network system call. Its
remaining cost pays for a sender that never holds a lock while it polls the
transport, which reentrant wakers need. Accept it and revisit with a profile
of a service whose exchanges are this small.

## What the verifier checks

[The root](../crates/ritsu-tls/proofs/transport.rs) imports ordinary Rust from
[the stream directory](../crates/ritsu-tls/src/stream/). Ghost histories have no
runtime storage. Their interpretation is a premise on the concrete operations,
not a second implementation. No new allocation, syscall or public API is needed.

- **Receive.** `Window::poll_fill` preserves unread bytes and appends exactly
  the reported input. A nonempty window is untouched. Pending/error cannot
  advance the input history. An arbitrary `consume` cut, including zero and the
  full length, partitions the old slice into consumed prefix and exact suffix.
  The proof needs the input length and rustls count bounds, not a guessed
  record size. The empty result of a refill signals transport EOF, not TLS EOF.
  For the [idle experiment](tls-idle.md), the poll bound is the actual offer
  (1 through 18,432), not its maximum. `publication_window` proves that even
  arbitrary new storage contributes no input; `short_input` checks promotion
  exactly on draining a full short offer. `async_feed` and `packet_and_poll`
  check the same suffix after `replacement`. The call sites, vector allocation,
  disposal of empty output storage and the inner I/O contract remain trusted.
- **Read.** `more` loops over checkpoints, queued sends, plaintext, a deferred
  error and more ciphertext. Only `take` may advance plaintext history. The
  outer `read` invariant equates the history increment to `dst[..count]` and
  preserves the error history until exit. Pending removes nothing. An error
  after progress accompanies the successful prefix as a deferred event; it
  cannot become a zero-length success. Only authenticated close permits zero
  for a nonempty destination. An empty destination says nothing about EOF.
- **Send.** Under the session lock `buffer + queued` is constant and the
  queue strictly shrinks. With exclusive ownership of the sender, until terminal failure,
  `collected = sent + remaining`, including progress hidden by a suspended
  inner write. Collection starts only when idle, staging ends before return,
  and `sent` only grows by a suffix. `collected` counts records for transmission,
  not alerts discarded after the inner write side closes. Control traffic can
  arrive between collections. `write` checks permission and drives prior work
  before accepting one vectored prefix. Its only Pending exit precedes
  acceptance. An immediate send error can mask acceptance, but leaves the
  sender failed. `closed` in this contract is the writer's admission state,
  not a claim that a reader prevents the other half from initiating shutdown.
  `records` and `more` prove safety, not that a peer eventually cooperates.
- **Close and failure.** `begin_close` preserves every earlier request and
  appends one close request on the first transition only. Two calls compose
  to one request. `fault::check` returns the original error once and leaves
  its kind installed for every later check. Empty operations, ordinary input
  errors and `Unsupported` from inner close are not sticky send failures.
  A reader can still return earlier plaintext before surfacing a failure.
  A dropped single `write` differs from a dropped `write_all`: the latter
  can have completed calls already. Keep `Transfer` to resume a whole slice.

The [adapter links](#production-adapter-links) check the record-work meter's
local allowance and turn decisions separately. [Turn tests](../crates/ritsu-tls/tests/turns.rs)
cover yielding and the allowance in the async and poll adapters.
The [record harness](../crates/ritsu-tls/tests/fuzz_records.rs) checks a separate
rustls refusal for consecutive TLS 1.3 key updates: the adapter returns
`InvalidData` after delivering earlier plaintext.

## Narrow external contracts and witnesses

These tests in [ritsu-tls](../crates/ritsu-tls/tests/) exercise the boundary;
they do not establish cryptographic security or prove a dependency correct.

| Assumed operation | Required behavior | Test |
| --- | --- | --- |
| rustls `is_handshaking` and configuration | Completion reflects the negotiated session; no early data path | `early_data_configurations_are_refused`, `eof_during_a_handshake_is_unexpected`, `accept_does_not_wait_until_tickets_are_taken` |
| `read_tls`, `process_new_packets` | Consume the counted prefix only, record raw EOF, reject bad records and expose earlier plaintext first | `single_byte_progress_completes_handshake_transfer_and_shutdown`, `a_corrupt_record_fails_both_peers`, `an_oversized_client_hello_is_answered_with_an_alert` |
| `reader().read` | FIFO plaintext; when drained, WouldBlock for more input, zero for authenticated close, UnexpectedEof for bare EOF | `eof_without_close_notify_is_an_error_after_the_plaintext`, `an_end_without_close_notify_is_an_error`, `single_bytes_and_hesitation_lose_nothing` |
| `writer().write_vectored` | Accept only the reported concatenated prefix; no acceptance on writer error; default 64 KiB batch bound | `several_buffers_share_a_record`, `write_returns_before_a_blocked_peer_and_flush_drains`, `exhausted_tls12_keys_end_the_stream_cleanly` |
| `wants_write`, `write_tls` to Vec | Report queued output, append a nonempty FIFO prefix when available; application payload is protected | `application_bytes_do_not_reach_the_wire_in_clear`, `single_byte_progress_completes_handshake_transfer_and_shutdown` |
| `send_close_notify` | Queue after earlier data; suppress a redundant alert after a close or fatal alert | `shutdown_ends_only_one_direction`, `exhausted_tls12_keys_end_the_stream_cleanly` |
| Transport and `Transfer` | Bounded counts, no hidden consumption on Pending read; a retained send resumes from its actual progress; `Unsplit` also needs drop-safe inner writes | `a_dropped_write_accepts_nothing_at_any_cut`, `one_dropped_read_at_any_cut_loses_nothing`, `every_operation_can_be_dropped_after_every_poll`, `an_unsplit_stream_is_full_duplex` |
| Locks, error conversion and wake delivery | Exclusive sender loan, kind survives conversion, registered callbacks run | `a_synchronous_transport_wake_can_reenter_the_other_half`, `a_failed_send_is_permanent_but_received_data_stays_readable`, `a_protocol_failure_releases_a_blocked_writer`, `large_bodies_cross_between_four_tasks_on_several_workers` |

The batch bound is **not** a 64 KiB limit on encrypted bytes, allocation capacity,
handshake state or total memory. Record expansion, tickets and alerts are extra.
Trust successful allocation, standard slice/Vec operations, pinning, normal drop,
non-panicking user code, conforming I/O and wakers, monotonic timers and eventual
executor service. No claim covers unwinding, malicious trait implementations,
clock fairness or the cryptography. See [trusted boundaries](tcb.md).

## Open compositions and attempted checks

A–E track the compositions in the table, not exceptions to its requirements.
The attempts used Verus `0.2026.12.27.fb52791` with matching compiler metadata.
See the [operation inventory](protocol-cancellation.md#tls) for individual APIs.

- **A — async reads and cancellation at every await.** `fill_window` now
  verifies the production await using `vstd::future`: the lawful future's
  successful count must fit the buffer. `async_feed` composes it with slicing,
  packet handling and consumption. Nonempty input survives unchanged, a failed
  refill preserves the window, and the completed input partitions into the
  consumed prefix and exact remainder. This is conditional on the contents
  of the backing buffer at completion. It does not verify `read_some` or the
  `read_append` callback. For `F: Future<Output=usize> + Unpin`, even given
  `old(f).obeys_future_laws()`, `Pin::new(f).poll(cx)` fails the postcondition
  `r is Pending ==> consumed(*final(f)) == consumed(*old(f))` for a stream
  consumption observation. A specification of intermediate effects is needed
  for cancellation, not just a bound on the eventual result. A direct probe
  of `append_from`'s scratch loan also rejected `LocalKey::with` and `RefCell`.
- **B — handshake publication and no cleartext bypass.** `handshake_exit`
  rules out both success flags while handshaking and the ticket shortcut on
  failure. `dropping_each_handshake_poll_releases_both_directions` tests every
  pending poll on either selected side of a valid scripted handshake, including
  `Accepting::read` and `Accepting::accept`. It checks disposal, not peer identity. The actual `is_handshaking`, `writer` and `write_tls` calls had no
  specifications. A generic handshake loop with async `flush` and `process`
  was rejected: `Verus does not currently support impl Trait types in trait
  definitions`. Lending the driver to an async callback instead failed at
  `advance(&mut driver, flush).await`: `AsyncFnMut` is not declared to Verus.
  The smaller `async fn flush<D, A: AsyncFnMut(&mut D) -> bool>(mut d: D,
  mut a: A) -> bool { a(&mut d).await }` still fails there. Instead, `flight`
  and `resume` are production steps. `publication` checks an arbitrary iteration:
  only completed, nonfailed handshakes can issue `Complete`, and only server
  TLS 1.3 tickets can skip a successful flush. The driver first checks sticky
  failure after flushing. `flight` now lends its owned handle to the observer.
  The ticket, flush, retry and publication paths preserve that exact value.
  `Complete` owns the writer's existing `Arc`, not a separate permission next
  to a selectable handle. Both write paths call `Shared::poll_parts` with
  only the completion, from which it borrows the sender and session. The
  publication control passes another handle with identical observations.
  On success
  the collected history contains the entire guarded `encoded` queue for the
  accepted prefix after any previous drain. The control skipping `first_batch`
  fails even if it returns the right count. No extra wait, lock, buffer or
  transport call. This proves handle flow, not allocation identity or stability
  of the rustls object behind the lock. The observer, driver and `Batch`
  adapter still need review. Even replacing the session with an immutable-by-
  convention numeric identity fails `ensures r` with the shared `std_specs`
  lock contracts. Two successful acquisitions may observe different protected
  values unless every mutation preserves the identity. Poison is excluded
  here only to isolate that obligation. The wire marker test is not secrecy.

  ```rust
  fn same(m: &Arc<Mutex<u64>>) -> (r: bool) ensures r {
      let a = match m.lock() { Ok(g) => *g, Err(_) => return true };
      match m.lock() { Ok(g) => a == *g, Err(_) => true }
  }
  ```
- **C — cancellation of the concrete send, limits and shutdown on the wire.**
  `Pin<Box<dyn Future<Output=T> + Send>>` failed with `Verus does not currently
  support dyn with more than one trait`. `Transfer::new` and `write_all` also
  lack imported contracts. The pinned vstd Future specification relates a
  lawful future's eventual result, not its partial I/O. Even before erasure,
  polling `F: Future<Output=usize> + Unpin` with the future-law premise fails
  both prefix growth of `sent` and conservation of `sent + unsent` on Pending
  for independent byte-history observations. Minimal failing body and clause
  (`delivered` is an uninterpreted observation returning `Seq<u8>`):

  ```rust
  fn cut<F: Future<Output=usize> + Unpin>(op:&mut F, cx:&mut Context<'_>) -> (p:Poll<usize>)
      requires old(op).obeys_future_laws(),
      ensures p is Pending ==> delivered(*old(op)).is_prefix_of(delivered(*final(op))),
  { Pin::new(op).poll(cx) }
  ```

  The production [slot](../crates/ritsu-tls/src/stream/transfer_slot.rs)
  is now generic over the operation. `advance` polls once. Pending must retain
  that operation and batch, with the old wire plus unsent suffix unchanged.
  Ready restores the writer and batch; success discharges the entire tail.
  [Cancellation](../crates/ritsu-tls/proofs/suspended_send.rs) composes arbitrary
  cuts: the wire grew by precisely the interval between the two byte cursors.
  The ghost cursor counts physical progress, **not** just `Transfer::position()`:
  one inner write may have moved bytes before reporting a count. `perform`
  still owns the same pinned future and buffer; no second cursor, allocation,
  lock, poll or change to batching. The [poll contract](tcb.md) remains an
  assumption about that future. With `op: &mut Pin<Box<F>>`, even before
  erasure, `op.as_mut().poll(cx)` is rejected at `Pin::as_mut` (unsupported).
  Removing the projection as in `cut` above still fails both clauses below
  for integer observations `confirmed` (Transfer position) and `physical`
  (bytes acted on by the writer). A poll contract must bound hidden progress
  and preserve it over suspension, including when the next caller resumes.
  A final count or a pinning contract alone cannot establish this. Flush,
  close and physical progress on failure also remain external.

  `every_flush_and_close_write_cut_resumes_the_same_transfer` drops the actual
  flush and half-close futures at every pending poll of a short-record fixture.
  The writer can suspend after taking bytes. Restarting must deliver the same
  plaintext, flush once, and produce one clean end without leftover wire bytes.
  A suspended close refuses new writes. This tests the pinned adapter, not
  arbitrary writers, failures or the rustls alert queue contract.

  `resume_records` now checks `write` followed by another caller driving
  `records`, as during shutdown. Pending accepts nothing even across this
  cut. Success adds exactly the reported prefix. Until failure the entire
  collection at the cut prefixes sent plus remaining bytes; only a ready
  drain puts that prefix wholly on the wire. This uses the same sender and
  the `Records` contract, not a proof of the lock or pinned adapter.

  Even before the flush, Verus rejects this smaller close-order check:

  ```rust
  fn close_queue<C: steps::Notify + output::Queue>(mut conn: C) {
      let ghost prior = output::queued(conn);
      let mut closed = false;
      steps::begin_close(&mut closed, &mut conn);
      assert(prior.is_prefix_of(output::queued(conn)));
  }
  ```

  `Notify` describes requests, not ciphertext. Linking accepted plaintext
  to those requests and the alert to the actual FIFO needs a rustls contract
  covering suppressed alerts too. The once-only request and authenticated
  EOF proofs do not establish once-only transmission.

  ```rust
  // Same cut, with an additional n: usize argument for the batch length.
  requires old(op).obeys_future_laws(), 0 <= confirmed(*old(op)) <= physical(*old(op)) <= n,
  ensures p is Pending ==> confirmed(*old(op)) <= confirmed(*final(op)) <= physical(*final(op)) <= n,
          p is Pending ==> physical(*old(op)) <= physical(*final(op)),
  ```
- **D — session failure visibility.** `packet_and_poll` composes the
  [session steps](../crates/ritsu-tls/src/stream/session_steps.rs) with
  `Window::consume` and `report` from arbitrary previous state. Ingest failure
  consumes zero. Packet rejection consumes the reported prefix. Neither a
  successful feed nor a later check can clear failure, though another fault
  may replace its value. The same locked observation decides whether to
  signal the sender. Only the reader feeds the connection. The next write
  permission check rejects a failure even after shutdown; a ready reader
  result takes precedence, but WouldBlock gives the same converted failure.
  This says nothing about a write already admitted before the failure, or
  when a notified task runs. A deferred input error is separate and consumed
  once. The rustls operations and translation to typed events remain trusted.
  For transport errors, `both_halves` now starts at `fault::record` with an
  empty latch and checks both reports. An unconditional end of both halves
  would contradict `poll_input`: ready input wins before `Sender::check`,
  and an ordinary read error never calls `record`. See
  `a_failed_send_is_permanent_but_received_data_stays_readable`. The proof
  needs both callers to reach the same latch, not just share a connection.
- **E — unbounded wake delivery.** The outer loan's requests are proved above.
  With the shared std guard contracts, the inner fan-out probe still rejected
  `Waker`, `Waker::wake` and explicit `drop(guard)`. Even a generic `Turn`
  destructor with `opens_invariants none` and `no_unwind` failed on
  `self.waiting.take()`: vstd's `Option::take` may open invariants that Drop
  cannot. This is not evidence of a missing wake. [Loom](../crates/ritsu/loom/tests/tls.rs) runs the production
  registration, finish, wake, loan return, cancelled turn and paused-writer
  code with Loom synchronization. Moving registration after the readiness
  check strands a reader in the control.

  [Split wake](../crates/ritsu-tls/proofs/split_wake.rs) now verifies the
  [production pair](../crates/ritsu-tls/src/stream/fanout.rs). Registration
  replaces only its own side. Detachment empties both slots and returns both
  exact values. Transport wake dispatches each present task once in read,
  write order; completion dispatches only the other side. This includes
  replacement after cancellation, even for equal task identities. The
  scanner drops `register` from direct gaps because of the shared name;
  `wakers.rs` itself remains unverified. Linking each detach to one dispatch
  across unlock, reentry and unwinding still needs a tracked obligation. The models do not explore the executor,
  arbitrary user futures, all timer races or an unbounded number of turns.

## Reproduce

```sh
python3 scripts/run-proofs.py --fresh crates/ritsu-tls/proofs/{transport,sender_history,suspended_send,split_wake}.rs
bash scripts/tls-control.sh
bash scripts/tls-send-control.sh
cargo +stable test --locked -p ritsu-compat --features hyper --test requests
cargo +stable test --locked --manifest-path crates/ritsu/loom/Cargo.toml --test tls
cargo +stable test --locked -p ritsu-tls --features test-clock,ritsu/internals \
  --lib --test cancellation --test duplex --test failures --test negotiation --test poll --test rhythm --test stream
bash scripts/check.sh affected
```

`library-proofs` discovers the roots, `io-controls` runs the production mutations,
`models` includes Loom, and `duplex` watches the extracted stream modules.
The controls require the specific failed precondition or postcondition, not a compile error.
