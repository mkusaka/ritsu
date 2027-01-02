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
- A time limit is the same trap when peer input restarts it. For the HTTP
  client's write limit the guard is `a_trickled_head_does_not_extend_a_stalled_upload`
  in [duplex.rs](../crates/ritsu-http/tests/duplex.rs). A WebSocket message's
  limit counted waiting time only; the guard is
  `input_that_is_always_ready_does_not_extend_the_time_of_a_message` in
  [liveness.rs](../crates/ritsu-ws/tests/liveness.rs).

## State

`In use` means a check is on main; `in trial` means evidence is being gathered,
not that the check passed; `refused` records a missed bar; `planned` is a
candidate, not an implementation or an adoption promise. **Not a lint**
means the obligation needs a type, proof, test or executed count; do not
rescreen it as a source pattern.

| Guard or candidate | State | Page or branch |
| --- | --- | --- |
| Rustc and Clippy default lints with warnings denied | In use | [Checks](ci.md) |
| Unsafe and atomic source inventories | In use | [Trusted code](tcb.md), [checkers](checkers.md) |
| Allocation, instruction and syscall limits | In use | [Zero-cost checks](zero-cost-checks.md) |
| Controlled histories and proof controls | In use | [Checking](checking.md), [checkers](checkers.md) |
| Ordinary mutations of WebSocket, TLS and HTTP | Scheduled | [Weekly protocol mutations and survivor ledger](checking.md#weekly-protocol-mutations) |
| Termination of the WebSocket flush and pump loops | In use | [WebSocket proof](websocket-proof.md#flush-loops-end) |
| Near-verbatim function duplication | In use | Decision 0071 in [decisions](decisions.md) |
| Guarded waker and interrupted success | In trial | `exp/defect-lints-2` |
| Broad callback MIR gate and lexical restarted-deadline gate | Refused | `exp/defect-lints-2` |
| Exact machine-code equality as a general cost gate | Refused | [Zero-cost checks](zero-cost-checks.md) |
| Linked cost witnesses by symbol, not a general gate | In trial | `exp/static-cost-checks` |
| Heap and stack test macros | Planned | `exp/memory-assert` |
| Recorded count policy | In trial | `perf/cost-regressions` |
| Profile assertions | Planned | `exp/prof-assert` |
| Needless-copy and clone checks | Planned | `exp/copy-lints` |
| One gate for finished HTTP/1.1 output | In use | [Transport prefixes](http-server-proof.md#transport-prefixes) |
| Ready, cancel, wake, capacity and wire-progress histories | Not a lint | [Historical inventory](#historical-inventory) |
| Cost per hot path, clock reads, foreign Drop and lock order | Not a lint | [Historical inventory](#historical-inventory) |
| Unbudgeted time across retries and safe cancellation | Not a lint | Absolute deadlines and [deterministic cuts](defect-lints.md#what-failed) |
| Sensitive values escaping redaction, unowned tasks or peer-driven admission | Not a lint | [Type boundaries and behavior checks](plan.md#security-policy) |
| Typed peer-boundary diagnostics and unsafe justification | In trial | [Clippy screen and targeted deny](#typed-screen) |
| Scoped arithmetic in Room stock and WebSocket retention | In trial | [Compiler replay](#scoped-arithmetic) |
| Test-block observer wake budget | In trial | [Wake replay](#observer-wake-budget) |
| Enforce a leading empty-read guard on every `AsyncRead` implementation | Refused | [Source pilot](#leading-empty-read-guard) |

## Historical inventory

The first eleven rows account for all 50 obligations in the [defect ledger](defect-lints.md#what-failed). Other rows group repeated performance decisions and trial misses by the property a guard can actually observe; numbers refer to the [decision log](decisions.md). A proposed form is not an existing guard. Scope is the item, test trace or CI cell named in the row or linked evidence, not every caller of a similarly named API.

| Finding class and sources | Best guard and scope | State, boundary or next control |
| --- | --- | --- |
| Foreign callbacks, destructors or wakes under a lock or before a role is released (10); [callback recall](defect-lints-recall.md#callback-analysis-compiler-witnesses-are-not-a-role-model); 0164, 0166–0169, 0181, 0186, 0197, 0233, 0240, 0245, 0267, 0295, 0311, 0321, 0324, 0356 | Own guarded-waker lint for direct calls, callback-order tests and model for role/publication boundaries | Lint in use on this branch; transitive MIR refused (5/10, 0/86); role changes need an explicit capability and cannot cover arbitrary foreign `Drop` |
| Incomplete I/O reported as success (3); [HTTP follow-up](defect-lints-recall.md#http-output-keep-the-preflight-rule-as-a-narrow-audit); 0232, 0258, 0268, 0360, 0363, 0364, 0367, 0434, 0451, 0454, 0493 | Completion receipt type for each output owner; own explicit `Interrupted => Ok` lint; scripted byte and flush receipts elsewhere | Lint in use on this branch; HTTP audit optional (3/5 across it and the lint); typed receipt only a standalone trial |
| Seat, credit or observer survives an exit (5); 0045–0047, 0148–0149, 0156, 0182, 0225, 0239, 0314–0315, 0322, 0328, 0369, 0371–0373, 0393–0395 | Owned drop/refund type then model: cancellation, close, unwind and credit conservation in admission, body and pools | Not a lint; types and models in use, and `mem::forget` and generated `Drop` remain distinct obligations |
| State commits before a fallible or cancellable operation (3); [typed receipt trial](defect-lints-recall.md#a-token-for-calling-foreign-code-would-change-runtime-ownership); 0058, 0193, 0195, 0256, 0265, 0309–0310, 0317, 0325, 0330, 0360, 0437 | A checked cursor and single-use receipt; inject cancellation after each partial poll and compare exact prefix/state | Not a lint; cursor checks in use, but no generic source rule infers the committed state |
| Lost delivery on check/register/sleep (4); 0075, 0112, 0115, 0121, 0138–0141, 0150, 0186, 0218, 0297, 0337, 0351, 0358–0359, 0361, 0374, 0386–0388, 0485 | Model or proof of check/use ordering, timer scan and permits; native counter saturation regression for eventfd | Not a lint; Loom/Verus and native regressions where linked; a wake request is not delivery |
| Missing work bound in a turn (5); 0014–0015, 0104–0105, 0152, 0154, 0168, 0184–0185, 0199, 0213–0214, 0255, 0270, 0341, 0347, 0355, 0368, 0370, 0375–0378, 0403, 0413, 0462 | Per-turn executable counter under ready input paired with progress and bounded-work model | Not a lint; scripted cooperative budgets in use; a future size limit is not a work bound |
| Live collections exceed admission or byte limits (3); 0059–0060, 0194, 0208–0209, 0248–0250, 0252, 0254, 0261, 0274, 0345–0346, 0466, 0470, 0472–0474, 0478–0479 | Validated framing and credit types; stateful saturation, retire and sibling progress tests | Not a lint; include borrowers and retired allocations, not just vector length |
| Interruptions misread or retry renews its deadline (7); 0069–0070, 0130, 0212, 0227, 0230, 0234–0235, 0244, 0268, 0329, 0374, 0412, 0435, 0439–0441, 0481–0482 | Typed absolute deadline and interruption result; deterministic clock cuts for stalls, retry and actual I/O | Not a lint for renewal; even the typed method ban cannot tell which deadline a retry spends |
| Unwind, stale identity or bad arithmetic (5); 0024–0025, 0055, 0102–0103, 0143–0146, 0171, 0201–0202, 0219–0221, 0236, 0239, 0247, 0266, 0289–0290, 0318–0319, 0338–0339, 0352–0354, 0357, 0383, 0385, 0483 | Unique pin/identity types; rustc `invalid_atomic_ordering` for invalid pairs; narrow Clippy arithmetic plus Miri and bounded identity/wrap tests | Miri detects actual alias misuse, not all schedules; legal weak orderings need a separate visibility oracle |
| Parser policy differs across paths (2); 0068, 0072, 0088, 0099–0100, 0200, 0222–0223, 0265–0266, 0292, 0298, 0304, 0316, 0333–0336, 0434, 0475 | Validated shared input types and paired parsing/fuzz controls | Not a lint; type boundary in use; one error branch does not mean consistent acceptance |
| Fixture fails to exercise the intended cut (3); 0098, 0116, 0192, 0217, 0273, 0288, 0404, 0406, 0409–0410, 0414–0415, 0442–0444 | Controlled bad variants, model assertions and coverage/mutation gates | Not a lint; check the witness, not that every defect has a mutant |
| Excess notifications per sleep, work item or handoff; 0004, 0011–0012, 0016–0017, 0036–0038, 0075, 0094–0097, 0106–0108, 0127, 0133–0134, 0138–0141, 0157–0164, 0173, 0175, 0215, 0291, 0294, 0302–0303, 0312–0313, 0340, 0342, 0389–0391, 0396, 0484–0488; [peer wakes during sleep](performance-guide.md#patterns-worth-checking-first) | Test block counts recipient wakes/locks; native CI counts notification requests, kernel calls, actual switches and worker moves separately | Not a lint; [wake budgets](#observer-wake-budget) cover selected cuts, not native serial-sleep peers |
| Extra clock reads or watchdog work per turn; 0092, 0136, 0168, 0320, 0376, 0425–0426, 0431–0432, 0436, 0487; [two-clock trial and follow-up](trials/README.md#rejected) | Count actual clock reads, registrations and timer rearms on ready and pending turns, then check adverse timer coverage | Not a lint; independent clocks can be required; an extra read does not price CPU |
| RMWs, outlined ARM64 atomics and stronger ordering; 0028, 0055, 0077–0079, 0358, 0382–0383; [artifact trial](static-cost-checks.md#artifact-readout) | Existing atomic inventory and weak-memory controls first; binary scan for `__aarch64_*` helpers per target and executed RMW count for cost | Not a source lint for executed work or correctness of ordering; static RMW sites do not bound a loop, and LSE-only missed the portable CPU bar |
| Allocations, boxing, large futures and critical sections; 0024, 0026–0027, 0031–0035, 0067, 0078, 0080, 0082, 0123–0128, 0132, 0165, 0179, 0176–0178, 0203, 0252–0253, 0295–0296, 0300–0301, 0308, 0349, 0365–0366, 0398–0399, 0407, 0411, 0433, 0467 | `no_std` without `alloc` for eligible helpers; block allocator/stack/future-size assertion (memassert), elsewhere CI allocation and lock counts | Not a lint for live cost; existing [count limits](zero-cost-checks.md) do not prove that allocations are absent specifically while a lock is held |
| Linear sweeps or splits on sparse sets (join, queue, timers, streams); 0018, 0022–0023, 0029–0030, 0043–0044, 0101, 0104, 0182, 0188, 0257, 0263, 0318, 0320, 0397, 0416–0423, 0427, 0436, 0438 | Count rows/bytes visited at a named sparse/dense capacity and compare slope; model indexes or queue cursors separately | Not a lint; a `for` loop alone cannot say whether a row is needless |
| Small reads for known long bodies, unnecessary probes/flushes or lost batching; 0020–0021, 0043, 0081, 0086, 0089, 0093, 0117, 0123–0126, 0143, 0150, 0218, 0224, 0237–0238, 0242, 0246, 0256, 0259–0264, 0272, 0276–0278, 0281–0282, 0305–0308, 0326–0327, 0331, 0335, 0350, 0354–0355, 0363, 0426, 0428–0431, 0445–0462 | Count transport calls, bytes per call, copied bytes and flushes across controlled sizes, also validate exact wire and cancellation cuts | Not a lint; CI counts selected cells; some small reads preserve phase or backpressure |
| Copies, capacity and clone/drop traffic; 0040–0042, 0067, 0082–0085, 0090–0091, 0093, 0124–0125, 0162, 0182, 0193–0194, 0215, 0221, 0261–0262, 0269, 0271–0272, 0281–0282, 0287, 0292, 0295, 0298, 0316–0317, 0324, 0327, 0416–0424, 0427–0428, 0445–0460, 0480 | Clippy `waker_clone_wake`, `redundant_clone` or `unnecessary_to_owned` for matching shapes, then copylint/operation counts | Source suggestions need ownership and cost context; rejected static Box/Vec/Arc substitution hints are not memory wins |
| Called/indirect, panic, lock and stack codegen; 0021, 0041, 0078, 0183, 0296, 0433; [static cost tools and linked roots](static-cost-checks.md#existing-tools-observed-not-inferred-from-feature-lists) | Existing Clippy boxing and unused-unsafe lints, isolated no-panic link control, measured stack/instructions, binary witnesses by symbol | Static gate refused (7/10 ARM64, 0/10 x86-64 closed); ir-assert exact equality refused for general costs; do not interpret an opaque poll or uninstantiated generic as clean |
| False sharing, worker handoff and locality; 0001–0003, 0007–0013, 0065–0066, 0107–0108, 0122, 0129, 0157–0161, 0176–0180, 0198, 0342, 0389, 0396, 0405, 0484–0488; [ARM64 and Xeon](performance-guide.md#patterns-worth-checking-first) | Layout assertion only for actual padded fields; CI count actual moves/switches with matched hosts; otherwise no portable cost lint | Not a lint; padding reduced refills without a reliable CPU gain; host scheduling is outside Rust |
| Spin, fairness, priority and long-tail tradeoffs; 0005–0008, 0019, 0025–0028, 0037–0039, 0048–0050, 0063, 0087, 0095–0097, 0110, 0170, 0185, 0283–0286, 0302–0303, 0341–0347, 0377–0378, 0390–0391, 0396, 0405, 0485–0488 | Model bounded help and useful progress; paced response and held-work p99 cell; otherwise no lexical fairness lint | Not a lint; role traces can diagnose who paid the latency, not prove fairness |
| Invalid measurement, missing hardware support, host/client ceilings, noisy duplicates, tracing shifts and wrong build; 0109, 0180, 0183, 0191, 0224, 0241, 0273, 0379–0380, 0382, 0411, 0414, 0449, 0456, 0463–0464; [diagnostic order](performance-guide.md#order-of-work) | CI validate provenance, duplicates, counter support, sample pairing, replies and client headroom before a verdict | Not a lint; unsupported or invalid measurements are inconclusive, never zero |

The performance rows describe checkable mechanisms and measurement validity,
not every API, runner setting or unshipped forecast. See each source for
its environment and trust assumptions. The decision numbers in the linked
trial branches are branch-local.

The initial 48 single-line text probes found no actionable sample. That is
a reason to stop screening with text, not evidence that the classes are
covered. Keep the typed results and the history-based checks instead.

## Typed screen

Stable 1.101.0 / Clippy 0.1.101, macOS ARM64. Run `cargo +stable clippy
--locked --workspace --all-targets --all-features --message-format=json --`
with `-W clippy::NAME` for the lints below, in order. The first eight were
judged only in the HTTP protocol crate, WebSocket frame, TLS wire (including
its path modules), HTTP/2 and HTTP/1 `server_input`. Others were judged
across tracked crates. Include fixture diagnostics in the screen, not in
the production deny policy. Deduplicate by lint, normalized path and
primary line/column; inspect up to five evenly spaced sites in that order.
The all-workspace run hit Clippy's demo Send-probe recursion error (101);
`--exclude ritsu-demo` passed (0), as did a separate demo run without
`future_not_send` (0). That demo lint is inconclusive, not zero.

For the two configured lints use a scratch `clippy.toml` with
`CLIPPY_CONF_DIR`: `await-holding-invalid-types` lists the six guard types in
`ritsu::sync::locks`, `ritsu::primitives::OwnedPermit` and
`ritsu_core_proto::scope::Permit`. `disallowed-methods` lists
`std::thread::{sleep,park,park_timeout}`, `std::fs::{read,write,File::open}`,
`std::net::{TcpStream::connect,TcpListener::accept}`,
`ritsu::time::{timeout,limit::timeout}` and `tokio::time::timeout` as separate
fully qualified entries. Review relative wait versus blocking separately;
Clippy matches calls, not their executor or retry lifetime. Restricting
those diagnostics to the source ranges of named `async fn`s leaves four
blocking hits and 21 relative-timeout hits. The four are the demo's
intentional shutdown stall, two closures submitted to the file pool, and
accept on an already nonblocking listener. The five relative samples are a
hook deadline, a duplex wait bounded by remaining time, a single connect,
a one-shot transport look and intentional Unix datagram readiness retries.
None establishes a new unbounded network operation.

| Clippy lint | Sites | Sample judgment and disposition |
| --- | ---: | --- |
| `arithmetic_side_effects` | 477 | 0 actionable, 4 bounded or fixtures, 1 unresolved packed Cookie size expression; deny in the verified HTTP/1 cursor, TLS wire and WebSocket header/masking scopes, not the full set. |
| `cast_possible_truncation` | 131 | 0/5 actionable: body-window and WebSocket guards, checked packed length, two fixtures; deny in the narrow boundaries and byte encoders with explicit existing bounds. |
| `cast_sign_loss` | 2 | 0/2 actionable: HTTP/2 `writable` clamps to nonnegative with verified window bounds; the second is a fixture parity flag. Deny in the named production scopes. |
| `indexing_slicing` | 459 | 0/5 actionable: proved decoder prefix, field array loop, QPACK static table loop, vectored part count and WebSocket framing cursor. Deny where the short cursor proofs cover the operations. |
| `string_slice` | 4 | 0/4 actionable: three stored UTF-8 component boundaries and one delimiter at a character boundary. Keep their precise contracts and deny new sites there. |
| `unwrap_used` | 635 | 0/5 actionable: four test oracles and private TLS wake bookkeeping. The library-only peer cut has 23 sites; enable only in cleared scopes. H2 driver/mail remain outside this denial. |
| `expect_used` | 8 | 0/5 actionable: token encoding, two fixtures and two verified output preconditions. The production scopes deny it with named exceptions. |
| `panic` | 18 | 0/5 actionable: four test oracles and the deliberate convenience constructor; real wire status parsing is fallible. Deny in production peer scopes. |
| `unused_async` | 1 | 0/1: a ready async fixture for the limit API. No rollout. |
| `future_not_send` | 43 | 0 confirmed, 3 intentional local/test cases, 2 public/generic readiness paths need a Send promise before changing bounds. Prefer a positive Send bound on an API that promises it. |
| `must_use_candidate` | 385 | 0 confirmed drops: test history keys and four getters, constructors or optional wake/close results. Annotate an operation contract only when dropping it is itself a mistake. |
| `let_underscore_future` | 0 | Already on; no current hit to grade. |
| `map_err_ignore` | 55 | 0/5 actionable: elapsed tokens, example capacity/interruption summaries and deliberate panic-to-I/O reporting. Preserve redaction and public error contracts. |
| `mem_forget` | 26 | 0/5 actionable: three model/fixture withdrawals and two ownership-transfer paths. A leak or reservation obligation is not a property of `forget` alone. |
| `undocumented_unsafe_blocks` | 9 | 5/5 sampled actionable; all nine existing sites in the Loom test and two allocator fixtures lacked local justification. Document them and deny in those tests. No unsafe operation was added. |
| `await_holding_invalid_type` | 17 | 0/5 actionable: demo metadata must match the opened file, the accept loop reserves a seat, two tests hold capacity intentionally, and the rate queue keeps its turn intentionally. The held resource is real but the deadlock claim is not established. |
| `disallowed_methods` (blocking) | 167 | 0/5 actionable: engine parks and test-thread sleeps, waits or synchronous reads. A typed call does not establish blocking a poll. |
| `disallowed_methods` (relative timeout) | 260 | 0/5 actionable: one-shot connect, a cleanup budget, and three fixture deadlines. A retry renewing a budget is **not a lint**; use a bounded deadline and clock replay. |
| `significant_drop_tightening` | 99 | 0 confirmed, 4 lock/scheduling fixtures or tightly scoped state transitions, 1 kqueue release placement needs its proof. No automatic lifetime shortening. |
| `mutex_atomic` | 0 | No current hit; replacing a lock also changes its ordering contract. |
| `large_stack_frames` | 0 | No current hit; Clippy's frame estimate does not bound call depth or a deployed stack. |

### Targeted deny

All eight lints run at deny in the verified HTTP/1 `server_input` adapter
and TLS `wire` module. The WebSocket frame denies truncation, sign loss,
string slicing, `unwrap`, `expect` and explicit `panic`, plus arithmetic and
indexing in its admission rules and masking. HTTP protocol
production modules deny sign loss, string slicing, `unwrap`, `expect` and
explicit `panic`; HTTP/2 driver production modules deny sign loss, string
slicing, `expect` and explicit `panic`, with extra cast/unwrap checks in the
verified selection, output and retirement code. Arithmetic, indexing and
truncation outside the named deny scopes remain warning evidence, not a claim
of zero open issues. Exceptions name the proof, type/guard invariant or
intentional failure boundary at the operation; no module is given a blanket
allow. The production Rust diff adds lint attributes, not executed
operations. The costgate trial needs Linux x86-64 or ARM64 with Valgrind,
binutils and strace; this Mac screen does not report measured instruction
counts. Standalone `clippy-driver --emit=metadata` refuses all eight planted
unchecked shapes (1) and accepts the same inputs handled with checked
arithmetic, fallible casts, safe slice access and `Option` propagation (0).
These are compiler controls, not additional defect replays.

## Guard trials on this branch

The admission bar is the one above. No new tool is necessary to check
unchecked arithmetic where the inputs have no proven bound. For wake cost,
select a single synchronous observer inside the existing deterministic
fixture before trying a whole-worker meter. For empty reads, require the
old `File::read` site to be found and its fix and harmless delegations to
clear; do not gate a structural rule that cannot distinguish those.

### Scoped arithmetic

Clippy 0.1.101 (stable Rust 1.101.0) with
`-- -W clippy::arithmetic_side_effects` on `ritsu-ws --lib` produced 314
reports including dependency sources. The first five were budget decrement,
remote credit decrement/increment, remote live decrement and a packed
counter's offset. All five have surrounding guards or an invariant and
none was confirmed actionable. Narrowing to `Outbound::load` still reported
the existing pong-count headroom expression on the fixed code. Neither broad
cut is used.

| Scope at `warn` | Local reversion | Fixed and harmless control |
| --- | --- | --- |
| `ritsu-ws::session::Outbound::load::retention_threshold` | `da49ac4a` parent expression `2 * self.write_buffer`: 1 report | Saturating multiply: 0 reports; the distinct pong arithmetic is outside this statement |
| `ritsu-core-proto::room::Room::used` | `471360bc` parent addition `state.free + kept`: 1 report | Saturating fold: 0 reports; ordinary arithmetic outside this method is unaffected |

At `warn` each replay exited 0 and was judged by the diagnostic, not status.
At `deny` the fixed libraries passed `cargo +stable clippy --locked -p PACKAGE
--lib -- -D warnings` (0); `ritsu-ws --test connection
maximum_write_buffer_can_load_a_chunk` passed (0). No present-tree reports
within either chosen scope were available for estimating precision. The
policy requires explicit checked/saturating/wrapping arithmetic in these two
scopes, not elsewhere. Existing stock-race Loom evidence remains separate.

### Observer wake budget

[`scopebudget::assert_wakes!`](scopebudget.md) measures the change in one
fixture observer's counter across a synchronous block. It is a test-only
dependency and is not selected by release builds with `internals`. A
budget assertion is a `deny` policy: returning within the budget is a
`pass`; a failing message names the scope and `over`. It does not measure
wakes to uninstrumented observers, asynchronous deliveries, or thread
activations. The integration-test source has no unsafe code in the macro
and is not compiled into the library.

On stable 1.101.0, target `cargo +stable test --locked -p ritsu --test
native_sync without_waking_an_overtaken_peer`. Restore the three historical
forwarding changes in the fair queue and its callers from `33933b13`'s
parent while preserving the newer reservation bookkeeping.
The first reversal did not compile (101): `waiting.first()` has since been
replaced by recovery into an empty ticket. With that equivalent spelling,
both old cuts reported one extra wake (101), and both fixed cuts passed (0).
The paired next-seat control still requires its one legitimate wake and
correct FIFO result. Strict Clippy on the test target passed (0). This is a
count on a deterministic test history, not timing, native notification
accounting or a new proof.

The same assertion now guards distinct production cuts in deterministic
fixtures: a virtual timer advance (budget from each generated schedule),
`Notify` selection and cancellation redelivery (one each), the original
channel retry, and H2 upload delivery (one wake per page and none extra
across its two turns). The existing exact counts, FIFO outcomes and byte
checks remain. Stable targeted tests passed (2 channel, 1 notify, 2 timer
property tests and 1 H2 upload). No runtime or native timing claim follows.

### Leading empty-read guard

A scratch Tree-sitter 0.25.2 / Rust grammar 0.24.2 pilot inspected the first
statement of every syntactic `AsyncRead::read` implementation for `if
parameter.is_empty() { return Ok(0); }`. It found the exact `File::read`
missing the guard in `0f1e085b`'s parent and cleared it after the fix. It
reported 17 current hits. Five evenly spaced samples had no confirmed true
hit: the server and WebSocket cases were fixtures (one always returns
zero), HTTPS and stdin delegate, and the futures-I/O adapter needs a separate
contract check. This rule also misses inherent and vectored reads; datagrams
must consume their packet even with an empty destination. Do not adopt the
lint or automatically insert guards. The existing first-poll file test and
stream/datagram controls test the actual behavior.
