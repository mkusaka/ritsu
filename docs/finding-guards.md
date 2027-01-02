# Guarding findings

A repaired defect or performance finding names its guard, or says why none
fits. Name the check at the point where the evidence is recorded; a test that
would pass on both sides of the repair is not a regression guard.

## Choose the smallest check that sees the mistake

| Check | Sees | Misses | Cost and when to use it |
| --- | --- | --- | --- |
| Type that rules it out | All typed callers must bring the right state, permission or validated input | Incorrect validation, `unsafe` contracts, and effects outside the type | Compile time and API change; first choice for ownership and wire state |
| `no_std` without `alloc` | An isolated module or crate cannot use Rust's allocation APIs without adding an allocation dependency | FFI, caller-supplied code and other dependencies can still allocate unless the boundary excludes them | Compile time; prefer for pure code that should never need the heap |
| Existing lint | The compiler or an established tool already knows the operation or type | Runtime state, paths and policies outside its analysis | Usually cheap; try rustc and Clippy before writing another lint |
| Own lint | A local convention with a precise source witness | Unresolved types, callees and macro expansion in a syntax lint | Cheap to run, costs maintenance; keep it narrow and reuse the parser |
| Assertion macro in a test | Work done in a named deterministic block: allocations, stack, future size, instructions, locks, syscalls, RMWs, wakes or switches | Unrun paths and events outside the meter | Cost of building and running a small test; use when executable work is the question |
| Link-time refusal | An instrumented optimized symbol still needs a forbidden support symbol (for example, a panic path) | Uninstrumented roots, indirect calls and linker or build differences | Needs a link and a planted failure; use for an invariant on a small closed boundary |
| Recorded count in CI | Work per operation in a checked workload on a pinned compiler or target | Other sizes, hosts and traces; a count is not time | More setup than a unit test; use for real crossing costs not visible in one block |
| Release binary check | What the linker kept, including outlined helpers and direct instructions | Stripped or indirect edges, execution frequencies and missing stack metadata | Needs the release build and symbol or instruction tools; use for code generation, not runtime timing |
| Model or proof | A schedule, ordering or invariant stated over explicit transitions and assumptions | Anything outside the model or unproved refinement | Higher setup cost; use when correctness depends on histories, not one visible source pattern |

## Adopt a guard

1. Write the bar first: name the scope and limit, the actual historical
   repair to revert, a harmless look-alike, the present-tree review and when
   to call the check inconclusive. Try existing tools first and record their
   names and versions, including misses.
2. Check that the old code is reported at the repaired site and the repaired
   and harmless cases are quiet. Review present-tree hits; at least half must
   be right. With zero hits, say precision is unmeasured, not 100%. Record
   refusals and the reason. A nearby warning or a failed build is not a hit.
3. Start at `warn`. Move to `deny` only after review, with zero open hits.
   `allow` disables enforcement, `warn` reports, and `deny` requires the
   promised check to pass. Report `pass`, `over`, `inconclusive` (measurement
   or analysis cannot settle it) or `not found` (the expected scope was not
   observed). The last two are not passes. An ordinary lint's empty diagnostic
   list is not a scope-resolving assertion.
4. Name a scope as `package::module::item`, followed where needed by `::case`
   (test case, named block or measurement cell). State the target and build
   separately. A source span or artifact symbol is evidence for that scope,
   not a substitute for it.

A macro may use unsafe code in test-only code or under a feature off by
default. Explain each unsafe block, run it under Miri where supported, and
show that a normal release has none of the measuring code: compare emitted
code with and without the assertion using [same-code](../scripts/same-code.sh)
or the symbol reader, and check that the runtime unsafe inventory did not
grow. For optimized-only work provide an optimized test build, without
turning that feature on in the normal release.

## Heap, stack and copies

Five ways to look for heap work, with different limits:

1. **Exclude `alloc`:** no Rust heap interface inside the named closed code;
   does not constrain imports, foreign code or caller-owned callbacks.
2. **Count a test block with an allocator shim:** allocations and bytes on
   exercised paths; define thread scope, reallocation and setup separately.
   It sees only calls through the instrumented allocator.
3. **Refuse a link:** forbid a heap support symbol on a closed, named path;
   does not prove that every allocator or indirect call was in scope.
4. **Inspect the linked release:** find calls and allocation witnesses in the
   artifact actually produced; an opaque edge is inconclusive, not zero.
5. **Record a workload count in CI:** catch repeated churn or retained bytes
   across a real operation; pin inputs and keep workload phases separate.
   Allocation counts, live bytes, allocator retention and RSS are not equal.

A future's size is not its poll stack, and an emitted frame is not a maximum
stack depth. Use a stack meter for exercised depth or complete frame/call
metadata where it exists. Count large copies, and `Arc` clone-then-drop pairs,
per operation on named hot paths. Count does not mean bandwidth or refcount
contention. Count branches that repeat the work, not merely their call sites.

## Loops that a peer keeps busy

A loop that waits for "nothing pending" never returns when input of the peer
can make new pending work, as pongs did for a WebSocket flush. No lint finds
this: the shape does not show whether input refills the condition, and the
refill can come from another task. What finds a recurrence:

- For the WebSocket flush and pump, a `decreases` measure over the production
  steps in the [session links](websocket-proof.md#flush-loops-end). A load
  without a bound fails it, and the pinned loop text fails with it.
- The `pings_` tests in
  [liveness.rs](../crates/ritsu-ws/tests/liveness.rs), with a peer that answers
  faster than the loop writes.
- For a new loop in protocol code, a row in the
  [sweep of such loops](security-protocols.md#loops-that-peer-input-keeps-busy)
  with its bound, then a measure, or a test whose peer never stops.

## State

`In use` means a check is on main; `in trial` means evidence is being gathered,
not that the check passed; `refused` records a missed bar; `planned` is a
candidate, not an implementation or an adoption promise.

| Guard or candidate | State | Page or branch |
| --- | --- | --- |
| Rustc and Clippy default lints with warnings denied | In use | [Checks](ci.md) |
| Unsafe and atomic source inventories | In use | [Trusted code](tcb.md), [checkers](checkers.md) |
| Allocation, instruction and syscall limits | In use | [Zero-cost checks](zero-cost-checks.md) |
| Controlled histories and proof controls | In use | [Checking](checking.md), [checkers](checkers.md) |
| Termination of the WebSocket flush and pump loops | In use | [WebSocket proof](websocket-proof.md#flush-loops-end) |
| Near-verbatim function duplication | In use | Decision 0071 in [decisions](decisions.md) |
| Guarded waker and interrupted success | In use | [Defect lints](defect-lints.md) |
| Broad callback MIR gate and lexical restarted-deadline gate | Refused | [Callback recall](defect-lints-recall.md), [defect lints](defect-lints.md) |
| Exact machine-code equality as a general cost gate | Refused | [Zero-cost checks](zero-cost-checks.md) |
| Linked cost witnesses by symbol as a general gate | Refused | [Static cost screen](static-cost-checks.md) |
| Heap and stack test macros | Planned | `exp/memory-assert` |
| Recorded count policy | In trial | `perf/cost-regressions` |
| Profile assertions | Planned | `exp/prof-assert` |
| Needless-copy and clone checks | Planned | `exp/copy-lints` |
| One gate for finished HTTP/1.1 output | In use | [Transport prefixes](http-server-proof.md#transport-prefixes) |
| Guard across await | Planned | `exp/finding-guards` |
| Permit held across await | Planned | `exp/finding-guards` |
| Losing select branch discards input | Planned | `exp/finding-guards` |
| Unbounded queue | Planned | `exp/finding-guards` |
| Unbounded retry | Planned | `exp/finding-guards` |
| Network wait without a deadline | Planned | `exp/finding-guards` |
| Spawn without an owner | Planned | `exp/finding-guards` |
| Blocking call in async work | Planned | `exp/finding-guards` |
| Ordering stronger than the proof needs | Planned | `exp/finding-guards` |
| Relaxed flag publishes protected data | Planned | `exp/finding-guards` |
| Wake or wake clone under a lock | Planned | `exp/finding-guards` |
| Double clock read | Planned | `exp/finding-guards` |
| Box pin in a loop | Planned | `exp/finding-guards` |
| Formatting on a hot path | Planned | `exp/finding-guards` |
| Vector grows despite known length | Planned | `exp/finding-guards` |
| Attacker-chosen keys or weak hasher | Planned | `exp/finding-guards` |
| Narrow cast of a length | Planned | `exp/finding-guards` |
| Arithmetic on external sizes | Planned | `exp/finding-guards` |
| Ignored writes | Planned | `exp/finding-guards` |
| Blocking Drop | Planned | `exp/finding-guards` |
| Panicking Drop | Planned | `exp/finding-guards` |
| Lock order inversion | Planned | `exp/finding-guards` |
| False sharing | Planned | `exp/finding-guards` |
| Missing must-use on an operation handle | Planned | `exp/finding-guards` |
| Public future unexpectedly not Send | Planned | `exp/finding-guards` |
| Large futures | Planned | `exp/finding-guards` |
| Large stack frames | Planned | `exp/finding-guards` |
| Async function without awaits | Planned | `exp/finding-guards` |
| Discarded future | Planned | `exp/finding-guards` |
| Broad error erasure | Planned | `exp/finding-guards` |
| Pending with no wake obligation | Planned | `exp/finding-guards` |
| Collection mutation runs a foreign destructor | Planned | `exp/finding-guards` |
| Unsafe block without a contract | Planned | `exp/finding-guards` |
| Forgotten reservation | Planned | `exp/finding-guards` |
| Indexing from a peer-derived offset | Planned | `exp/finding-guards` |
| Unwrap of a peer parse | Planned | `exp/finding-guards` |
| Fresh relative timeout in retry | Planned | `exp/finding-guards` |
| Unchecked time subtraction | Planned | `exp/finding-guards` |
| Single-byte I/O in a loop | Planned | `exp/finding-guards` |
| Clone only to wake | Planned | `exp/finding-guards` |
| Whole-table scan per turn | Planned | `exp/finding-guards` |
| I/O reports zero progress on nonempty buffers | Planned | `exp/finding-guards` |
| Ignored diagnostics on detached I/O | Planned | `exp/finding-guards` |
| Misconfigured accept nonblocking flags | Planned | `exp/finding-guards` |
| Write lock for read-only work | Planned | `exp/finding-guards` |
| Sensitive request fields in logs or Debug | Planned | `exp/finding-guards` |
| Spin without a scheduler or backoff boundary | Planned | `exp/finding-guards` |
| Heap work while a lock is held | Planned | `exp/finding-guards` |
