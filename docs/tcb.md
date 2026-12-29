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
