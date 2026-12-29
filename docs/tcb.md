# Trusted boundaries

The [acceptance ledger](p0.md) distinguishes proof and performance
evidence. This page records what remains trusted when executing each path.
The [lexical inventory](unsafe-sites.txt) covers the three production
source directories. Stable CI compares path, statement and multiplicity.
It cannot inspect macro expansions, dependency internals, surrounding
logic or generated code. Inspect safety comments on every change.

| Path | Required contract | Evidence and remaining assumptions |
| --- | --- | --- |
| macOS [kqueue owner](../crates/ritsu/src/io/kqueue.rs) | A registered descriptor stays open until its filters are deleted. User data is an integer token. | Native tests cover edges, closure, duplicate numbers and drop. The kernel removes filters of a closed descriptor. Edge delivery and rustix are trusted. No proof covers the filter calls. |
| Linux [ring owner](uring.md) | Single-shot SQEs reference initialized, immobile storage. Data stays live until a terminal witness. The drain NOP has no user pointers. | Slot proofs and synthetic fixtures rely on io-uring, Linux ABI semantics and correct generation mapping. A lost witness can retain storage indefinitely. |

## External assumptions

- Rust type checking, standard library synchronization, panic behavior,
  compiler atomics, target layout and allocation are trusted. Waker progress,
  nonblocking cleanup and fair thread scheduling are assumptions. The
  [blocking cleanup](io.md) contract bounds repeated panic disposal.
- The kernel, driver bindings, macOS kqueue and remaining async-io adapters and application
  syscall contracts remain outside Verus. The separate perf and Loom graphs
  are development dependencies. Run `scripts/dependencies.sh` to check
  selected production graphs.
- Verus, vstd, SMT solvers and temporal proof rules are in the verification
  TCB. SC proofs alone do not establish acquire/release correctness. The
  experimental iRC11 failed-CAS wrapper uses the expected operand in its Err
  relation. The queue and file proofs require the actual observation as
  an explicit premise. No equivalence to that wrapper is claimed.
- Miri checks executions and Loom explores bounded models. Neither provides
  exhaustive coverage of compiled production interleavings.

- [TLS transport](tls-proof.md): both poll loops use `Source`. Only `take`
  may remove plaintext, exactly the returned prefix, and return zero only
  on authenticated close for a nonempty destination. `process` and `deferred`
  must report errors faithfully. The poll and stream tests exercise these
  premises; Verus does not check rustls, the mutex guards or the implementation
  of the trait. `Records` and `Writer` similarly describe `Batch` under the
  sender lock. They require FIFO collection, exclusive transfer to the pinned
  send, conservation across short polls up to permanent failure, and the
  rustls vectored prefix contract. Cancellation, duplex and failure tests
  exercise these premises. `Input` requires a bounded poll read with no
  consumption on Pending or error. `Queue` assumes a nonempty rustls queue
  drains by a positive prefix into a Vec; `Notify` counts requests, not
  delivery. The single-byte transfer and repeated shutdown tests cover those
  calls. Fault reporting assumes `io::ErrorKind` survives conversion to
  `io::Error`. The unbounded loops prove safety, not termination.


### WebSocket transport

The [session clients](websocket-proof.md#session-obligations) assume a
serialized port slot, normal destructor execution (no leaked leases), and
no stream effect on cancellation of a pending operation. Successful writes
report exactly the consumed prefix. `Signals` counts calls after unlock:
`released` and `residue` broadcast on the corresponding events, and `pending`
observes work at the new lock acquisition, not necessarily at unlock. Event
registration, delivery, fair repoll and non-panicking callbacks are trusted.
`a_waiting_receiver_takes_over_a_cancelled_send`, `random_cancellation_with_both_forms`
and `a_blocked_sender_learns_how_the_connection_ended` exercise these adapters.

The [shutdown and wait client](../crates/ritsu-ws/proofs/support/ws_wait.rs)
uses integer ticks for `Instant` and `Duration` and an opaque numeric label
for the I/O kind. It assumes monotonic readings, matching comparisons,
checked addition for representable deadlines and saturated duration arithmetic.
It does not establish a platform clock range. `timeout_at` must poll the
operation first, arm and service its timer on Pending, and not convert an
interruption into progress. `Stopwatch` must be dropped exactly once. See
`interruption_does_not_renew_a_stalled_write_or_flush`,
`ping_and_message_deadlines_do_not_move_the_idle_limit`,
`invalid_write_counts_stop_without_replaying_the_prefix` and the
[liveness tests](../crates/ritsu-ws/tests/liveness.rs). Mask-key reservation
and the system random source are outside Verus; the frame tests check wire
behavior, not entropy.

### Standard collections and guards

[Shared specifications](../crates/verus-memory/proofs/support/std_specs.rs)
supplement vstd, not the runtime. The assumptions are restricted to std:

- Checked `str::from_utf8` accepts exactly `vstd::utf8::valid_utf8` and
  preserves the bytes. `Utf8Error::valid_up_to` gives the longest complete
  prefix. `error_len().is_some()` means no suffix repairs the input; otherwise
  at most three bytes remain. The value of a present error length is unused.
  `cargo +stable test --release --locked -p verus-memory --test checked_utf8`
  compares all 4,311,810,305 strings of zero to four bytes against RFC 3629
  byte ranges (debug checks through two). This tests std, not the equivalence
  of the recognizer to vstd or the contract on longer inputs.
- Normal consumption or drop of `VecDeque::drain` and `Vec::drain` removes
  exactly the range. The deque iterator is finite: each yielded item
  decreases its remaining length. `Extend` appends in iterator order for vectors and
  deques. No leaking the cursor, allocation failure or panic in drop.
- `BTreeMap::first_entry` exposes the least binding under a lawful order.
  `get` borrows its value, `remove_entry` transfers the pair and a resolved
  entry left alone retains it. Only these entry operations are specified.
- A successful `Mutex::lock` gives exclusive access through guard dereference.
  A client must prove its invariant initially and at each unlock. No claim
  about poisoned locks, fairness, unwind or guard leakage.

`cargo +stable test --locked -p verus-memory --test std_specs` compares
randomized traces against slices and a table of optional values, including
partial drains and reacquisition. This samples the assumptions; it cannot
establish std's implementation or the soundness of the verifier.

### Experimental HTTP/3 field sections

The [receiver proof](../crates/ritsu-http-proto/proofs/h3_fields.rs) is generic
in two synchronous, deterministic, non-unwinding operations (`Sections`).
Their results are uninterpreted, not assumed to be successful. The concrete
`Wire` implementation is checked by review and [tests](../crates/ritsu-http-proto/tests/h3_fields.rs),
not by the trait contract. `decode` selects the head or trailer budget and
calls [static QPACK](qpack-proof.md). Its Huffman reader is the verified
[HPACK bit loop](hpack-proof.md); the concrete tree, wrapper selection and
error translation are tested. `project` uses the shared token, method, host, target,
trailer and header checks and constructs the HTTP types, including joining
Cookie and preserving the declared length and sensitivity. These conversions,
std collection growth and drops are outside the non-unwinding proof. The
`h3_request` corpus compares the result to the HTTP/2 receiver on the same
lists. No clock, transport or user callback runs in the field layer.

### HTTP/2 vector reservation

[The frame proof](http2-frame-proof.md) supplies a standard-library
`assume_specification` for `Vec::reserve_exact`, which vstd does not model.
For one-byte elements and a requested total no greater than `isize::MAX`,
a successful return preserves vector length and contents. It says nothing
about capacity, allocation success or timing. The codec uses it only for
`Vec<u8>`. `full_padding_survives_payload_reservation_and_split` checks the
stored header across reservation; `frame_storage_and_wire_limits` checks
outgoing size and `discard_and_rejection_do_not_reserve_payload` checks
that skipped and rejected frames do not grow storage.

### HTTP/2 stream allocation and codec boundaries

The [stream root](../crates/ritsu-http-proto/proofs/h2_streams.rs) supplies the
missing std specification for `Vec::reserve_exact`: for the bounded requests
here (length plus additional at most 65,536), successful allocation preserves
the element sequence. No capacity or allocator behavior is inferred. See
`cancel_during_trailers_releases_padded_data_once` (fragment growth and live
entries) and `priority_ids_and_active_bound` (idle reservation). The frame
and field adapters supply values, not verified implementations of those
codecs. See [stream contracts](http2-proof.md).

### Recent ownership and service boundaries

- Optional inline readiness relies on a descriptor-local mutex and
  OnceLock overflow path. Both paths require syscall recheck. The
  generation checks do not establish kernel event delivery.
- Cursor checks interpret explicit file and permit drops using linear
  permissions. Actual destructor behavior, unwind and syscalls are trusted.
- Linux registration uses F_GETFL and F_SETFL. The caller must exclude
  concurrent flag changes through descriptor aliases. Idle shutdown relies
  on the registry lock excluding new references, the live worker retaining
  its Arc and a reserved epoll token waking the thread via eventfd.
- Ring timeouts depend on monotonic samples and kernel EXT_ARG support.
  Expiry grants no right to access memory. Terminal counters classify
  already retired slots and are never an input to ownership transfer.
