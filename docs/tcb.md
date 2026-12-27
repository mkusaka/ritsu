# Trusted boundaries

The [acceptance ledger](p0.md) distinguishes proof and performance
evidence. This page records what remains trusted when executing each path.
The [lexical inventory](unsafe-sites.txt) covers the three production
source directories. Stable CI compares path, statement and multiplicity.
It cannot inspect macro expansions, dependency internals, surrounding
logic or generated code. Inspect safety comments on every change.

| Path | Required contract | Evidence and remaining assumptions |
| --- | --- | --- |
| [Inline reply](../crates/ritsu/src/runtime/reply/inline.rs) | The future stays at a stable address from first pin through destruction. Only a successful poll owner can touch it. | [E2E](e2e.md) covers lifecycle and terminal rights. Pin projection, Arc layout and the raw pointer conversion need review. |
| [Strong](../crates/verus-memory/src/strong.rs) | Every dereference holds a live credit. Only the last release reconstructs the box. Send and Sync require both bounds. | [Queued ownership](../crates/verus-memory/proofs/index_progress.rs) checks equal-address release rights and payload detachment after rollback. [Memory](memory.md) checks release visibility. [Raw ownership](../crates/verus-memory/proofs/strong_raw.rs) uses the production `NonNull::new` and `as_ptr` expressions under vstd specifications. The `as_ref` borrow, Box conversions, allocator, unwinding and correspondence to arbitrary concurrent clones are trusted. |
| [BoxQueue](../crates/verus-memory/src/box_queue.rs) | A unique successful exchange receives the original box pointer, with matching type, layout and provenance. | [Storage](storage.md) checks the vacancy guard, packed CAS, sealed drain and allocation receipts with SC atomics. The shared release sequence removes the pointer before returning its mask bit. The weak projection uses PCell and supplied exchange events. Mapping native AtomicPtr operations to those events, Box conversion and destructor unwinding remain outside the proof. |
| [AtomicSlot](atomic-slot.md) | Only the successful BUSY claimant replaces the cell. No references escape. Publication precedes another claim. | SC ghost rights, iRC11 handoff histories, exact transfer, Loom and Miri cover different aspects. The mapping from PCell to UnsafeCell and raw replacement remains trusted. A suspended claimant can delay progress. |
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

### Recent ownership and service boundaries

- InlineQueue inherits the AtomicSlot contract. The seal excludes new
  reservations. The SC [drain](../crates/verus-memory/proofs/inline_progress.rs)
  preserves every queued value in order and accounts for the final offer.
  Progress assumes every in-flight holder returns its right.
  Raw header checks include layout and provenance for a typed allocation.
  The mapping to production Box and all concurrent clients is still open.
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
