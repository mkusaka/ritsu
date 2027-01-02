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
| Near-verbatim function duplication | In use | Decision 0071 in [decisions](decisions.md) |
| Guarded waker and interrupted success | In trial | `exp/defect-lints-2` |
| Broad callback MIR gate and lexical restarted-deadline gate | Refused | `exp/defect-lints-2` |
| Exact machine-code equality as a general cost gate | Refused | [Zero-cost checks](zero-cost-checks.md) |
| Linked cost witnesses by symbol, not a general gate | In trial | `exp/static-cost-checks` |
| Heap and stack test macros | Planned | `exp/memory-assert` |
| Recorded count policy | In trial | `perf/cost-regressions` |
| Profile assertions | Planned | `exp/prof-assert` |
| Needless-copy and clone checks | Planned | `exp/copy-lints` |
| One gate for finished output | Planned | `headfix` |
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
| Scoped arithmetic in Room stock and WebSocket retention | In trial | [Compiler replay](#scoped-arithmetic) |
| Test-block observer wake budget | In trial | [Wake replay](#observer-wake-budget) |
| Enforce a leading empty-read guard on every `AsyncRead` implementation | Refused | [Source pilot](#leading-empty-read-guard) |

## Historical inventory

The first eleven rows account for all 50 obligations in the [defect ledger](defect-lints.md#what-failed). Other rows group repeated performance decisions and trial misses by the property a guard can actually observe; numbers refer to the [decision log](decisions.md). A proposed form is not an existing guard. Scope is the item, test trace or CI cell named in the row or linked evidence, not every caller of a similarly named API.

| Finding class and sources | Best guard and scope | State, boundary or next control |
| --- | --- | --- |
| Foreign callbacks, destructors or wakes under a lock or before a role is released (10); [callback recall](defect-lints-recall.md#callback-analysis-compiler-witnesses-are-not-a-role-model); 0164, 0166–0169, 0181, 0186, 0197, 0233, 0240, 0245, 0267, 0295, 0311, 0321, 0324, 0356 | Own guarded-waker lint for direct calls, callback-order tests and model for role/publication boundaries | Lint in use on this branch; transitive MIR refused (5/10, 0/86); role changes need an explicit capability and cannot cover arbitrary foreign `Drop` |
| Incomplete I/O reported as success (3); [HTTP follow-up](defect-lints-recall.md#http-output-keep-the-preflight-rule-as-a-narrow-audit); 0232, 0258, 0268, 0360, 0363, 0364, 0367, 0434, 0451, 0454, 0493 | Completion receipt type for each output owner; own explicit `Interrupted => Ok` lint; scripted byte and flush receipts elsewhere | Lint in use on this branch; HTTP audit optional (3/5 across it and the lint); typed receipt only a standalone trial |
| Seat, credit or observer survives an exit (5); 0045–0047, 0148–0149, 0156, 0182, 0225, 0239, 0314–0315, 0322, 0328, 0369, 0371–0373, 0393–0395 | Owned drop/refund type then model: cancellation, close, unwind and credit conservation in admission, body and pools | Types and models in use; `mem::forget` and generated `Drop` remain distinct obligations |
| State commits before a fallible or cancellable operation (3); [typed receipt trial](defect-lints-recall.md#a-token-for-calling-foreign-code-would-change-runtime-ownership); 0058, 0193, 0195, 0256, 0265, 0309–0310, 0317, 0325, 0330, 0360, 0437 | A checked cursor and single-use receipt; inject cancellation after each partial poll and compare exact prefix/state | Cursor checks in use; no generic source rule infers the committed state |
| Lost delivery on check/register/sleep (4); 0075, 0112, 0115, 0121, 0138–0141, 0150, 0186, 0218, 0297, 0337, 0351, 0358–0359, 0361, 0374, 0386–0388, 0485 | Model or proof of check/use ordering, timer scan and permits; native counter saturation regression for eventfd | Loom/Verus and native regressions where linked; do not infer delivery from a wake request |
| Missing work bound in a turn (5); 0014–0015, 0104–0105, 0152, 0154, 0168, 0184–0185, 0199, 0213–0214, 0255, 0270, 0341, 0347, 0355, 0368, 0370, 0375–0378, 0403, 0413, 0462 | Per-turn executable counter under ready input paired with progress and bounded-work model | Scripted cooperative budget controls in use; a future size limit is not a work bound |
| Live collections exceed admission or byte limits (3); 0059–0060, 0194, 0208–0209, 0248–0250, 0252, 0254, 0261, 0274, 0345–0346, 0466, 0470, 0472–0474, 0478–0479 | Validated framing and credit types; stateful saturation, retire and sibling progress tests | Observed state must include borrowers and retired allocations, not just vector length |
| Interruptions misread or retry renews its deadline (7); 0069–0070, 0130, 0212, 0227, 0230, 0234–0235, 0244, 0268, 0329, 0374, 0412, 0435, 0439–0441, 0481–0482 | Typed absolute deadline and interruption result; deterministic clock cuts for stalls, retry and actual I/O | Existing cuts; broad relative-timeout source lint refused; `unchecked_time_subtraction` does not detect fresh deadlines |
| Unwind, stale identity or bad arithmetic (5); 0024–0025, 0055, 0102–0103, 0143–0146, 0171, 0201–0202, 0219–0221, 0236, 0239, 0247, 0266, 0289–0290, 0318–0319, 0338–0339, 0352–0354, 0357, 0383, 0385, 0483 | Unique pin/identity types; rustc `invalid_atomic_ordering` for invalid pairs; narrow Clippy arithmetic plus Miri and bounded identity/wrap tests | Miri detects actual alias misuse, not all schedules; legal weak orderings need a separate visibility oracle |
| Parser policy differs across paths (2); 0068, 0072, 0088, 0099–0100, 0200, 0222–0223, 0265–0266, 0292, 0298, 0304, 0316, 0333–0336, 0434, 0475 | Validated shared input types and paired parsing/fuzz controls | Type boundary in use; one error branch does not mean consistent acceptance |
| Fixture fails to exercise the intended cut (3); 0098, 0116, 0192, 0217, 0273, 0288, 0404, 0406, 0409–0410, 0414–0415, 0442–0444 | Controlled bad variants, model assertions and coverage/mutation gates | Checks that a witness was exercised, not that every defect has a mutant |
| Excess notifications per sleep, work item or handoff; 0004, 0011–0012, 0016–0017, 0036–0038, 0075, 0094–0097, 0106–0108, 0127, 0133–0134, 0138–0141, 0157–0164, 0173, 0175, 0215, 0291, 0294, 0302–0303, 0312–0313, 0340, 0342, 0389–0391, 0396, 0484–0488; [peer wakes during sleep](performance-guide.md#patterns-worth-checking-first) | Test block counts recipient wakes/locks; native CI counts notification requests, kernel calls, actual switches and worker moves separately | Call counts in use for selected cells; no bound on serial-sleep peers until a safe repair handles foreign alarms, blocked callbacks and concurrent timers |
| Extra clock reads or watchdog work per turn; 0092, 0136, 0168, 0320, 0376, 0425–0426, 0431–0432, 0436, 0487; [two-clock trial and follow-up](performance-guide.md#what-not-to-repeat-unchanged) | Count actual clock reads, registrations and timer rearms on ready and pending turns, then check adverse timer coverage | Proposed per-turn test; independent clocks can be required, and extra reads alone do not price CPU |
| RMWs, outlined ARM64 atomics and stronger ordering; 0028, 0055, 0077–0079, 0358, 0382–0383; [artifact trial](static-cost-checks.md#artifact-readout) | Existing atomic inventory and weak-memory controls first; binary scan for `__aarch64_*` helpers per target and executed RMW count for cost | Artifact probe in trial, not portability policy; static RMW sites do not bound a loop, and LSE-only failed the portable CPU go/no-go |
| Allocations, boxing, large futures and critical sections; 0024, 0026–0027, 0031–0035, 0067, 0078, 0080, 0082, 0123–0128, 0132, 0165, 0179, 0176–0178, 0203, 0252–0253, 0295–0296, 0300–0301, 0308, 0349, 0365–0366, 0398–0399, 0407, 0411, 0433, 0467 | `no_std` without `alloc` for eligible helpers; block allocator/stack/future-size assertion (memassert), elsewhere CI allocation and lock counts | Existing [count limits](zero-cost-checks.md); memory assertion lane owns new meters. These do not prove that allocations are absent specifically while a lock is held |
| Linear sweeps or splits on sparse sets (join, queue, timers, streams); 0018, 0022–0023, 0029–0030, 0043–0044, 0101, 0104, 0182, 0188, 0257, 0263, 0318, 0320, 0397, 0416–0423, 0427, 0436, 0438 | Count rows/bytes visited at a named sparse/dense capacity and compare slope; model indexes or queue cursors separately | Test/pinned CI where available; a `for` loop alone cannot say whether a row is needless |
| Small reads for known long bodies, unnecessary probes/flushes or lost batching; 0020–0021, 0043, 0081, 0086, 0089, 0093, 0117, 0123–0126, 0143, 0150, 0218, 0224, 0237–0238, 0242, 0246, 0256, 0259–0264, 0272, 0276–0278, 0281–0282, 0305–0308, 0326–0327, 0331, 0335, 0350, 0354–0355, 0363, 0426, 0428–0431, 0445–0462 | Count transport calls, bytes per call, copied bytes and flushes across controlled sizes, also validate exact wire and cancellation cuts | CI counts selected cells; some small reads preserve phase or backpressure. No generic ban on small reads |
| Copies, capacity and clone/drop traffic; 0040–0042, 0067, 0082–0085, 0090–0091, 0093, 0124–0125, 0162, 0182, 0193–0194, 0215, 0221, 0261–0262, 0269, 0271–0272, 0281–0282, 0287, 0292, 0295, 0298, 0316–0317, 0324, 0327, 0416–0424, 0427–0428, 0445–0460, 0480 | Clippy `waker_clone_wake`, `redundant_clone` or `unnecessary_to_owned` for matching shapes, then copylint/operation counts | Source suggestions need ownership and cost context; rejected static Box/Vec/Arc substitution hints are not memory wins |
| Called/indirect, panic, lock and stack codegen; 0021, 0041, 0078, 0183, 0296, 0433; [static cost tools and linked roots](static-cost-checks.md#existing-tools-observed-not-inferred-from-feature-lists) | Existing Clippy boxing and unused-unsafe lints, isolated no-panic link control, measured stack/instructions, binary witnesses by symbol | Static gate refused (7/10 ARM64, 0/10 x86-64 closed); ir-assert exact equality refused for general costs; do not interpret an opaque poll or uninstantiated generic as clean |
| False sharing, worker handoff and locality; 0001–0003, 0007–0013, 0065–0066, 0107–0108, 0122, 0129, 0157–0161, 0176–0180, 0198, 0342, 0389, 0396, 0405, 0484–0488; [ARM64 and Xeon](performance-guide.md#patterns-worth-checking-first) | Layout assertion only for actual padded fields; CI count actual moves/switches with matched hosts; otherwise no portable cost lint | Padding reduced refills without a reliable CPU gain; host scheduling is outside Rust and broad layout bans encode the rejected hypothesis |
| Spin, fairness, priority and long-tail tradeoffs; 0005–0008, 0019, 0025–0028, 0037–0039, 0048–0050, 0063, 0087, 0095–0097, 0110, 0170, 0185, 0283–0286, 0302–0303, 0341–0347, 0377–0378, 0390–0391, 0396, 0405, 0485–0488 | Model bounded help and useful progress; paced response and held-work p99 cell; otherwise no lexical fairness lint | Role trace for diagnosis, not proof; changing placement or polling can trade one user's tail for another's |
| Invalid measurement, missing hardware support, host/client ceilings, noisy duplicates, tracing shifts and wrong build; 0109, 0180, 0183, 0191, 0224, 0241, 0273, 0379–0380, 0382, 0411, 0414, 0449, 0456, 0463–0464; [diagnostic order](performance-guide.md#order-of-work) | CI validate provenance, duplicates, counter support, sample pairing, replies and client headroom before a verdict | No static runtime lint would enforce these. Unsupported or invalid measurements are inconclusive, never zero |

The performance rows describe checkable mechanisms and measurement validity,
not every API, runner setting or unshipped forecast. See each source for
its environment and trust assumptions. The decision numbers in the linked
trial branches are branch-local.

## Quick screen of planned lints

These are raw, single-line syntax probes, not lint diagnostics. Scan tracked
`crates/**/src/**/*.rs` (including inline test code, excluding model and Loom
packages), in Git path order, skipping lines starting with `//` or `*` after
whitespace. Use Python 3.13 regex search on each stripped line (unescape
Markdown table pipes first). Inspect first,
25%, middle, 75% and last matches (floor each index over `count - 1`), or all
if fewer than five. The count is from the initial guard checkout after the
source-trial merge. In the review `R` means actionable, `N` means harmless or
unrelated, and `?` means this evidence is insufficient. An unresolved hit
counts against promotion. Zero matches supplies no precision estimate.

| Candidate | Existing check or closest tool | Value | Probe (Python regex); count | Sample review |
| --- | --- | --- | --- | --- |
| Guard across await | Clippy `await_holding_lock`, `await_holding_refcell_ref` | High: deadlock, borrow failures | `\.lock\(\).*\.await`; 5 | 0R/5N: four async acquisitions; stdio locks inside a blocking callback |
| Permit across await | Clippy `await_holding_invalid_type` with configuration | High: capacity deadlock | `permit\w*.*\.await`; 9 | 0R/5N: these acquire or select the permit, not hold it across the await |
| Lossy select cancellation | None; scripted cancellation | High: lost input | `\bselect!\s*\(`; 15 | 0R/5N: macro implementation, not concrete losing futures |
| Unbounded queue | None; bounded type | High: live memory | `\bunbounded(?:_channel)?\s*\(`; 1 | 0R/0N/1?: supervisor child registration needs an ownership/admission audit |
| Unbounded retry | None; scripted budgets | High: runaway turn | `^\s*loop \{`; 151 | 0R/2N/3?: bounded parser and ticket loop; other loops need a budget/progress witness |
| Network wait with no deadline | None; test at owning API | High: stalled service | `\.(?:accept\|connect\|read\|read_exact\|write_all\|flush)\([^;]*\.await`; 112 | 0R/3N/2?: explicit server limit, non-network lock, listener admission; connect and TLS write need caller context |
| Spawn without ownership | rustc `unused_must_use` | High: stranded work | `\.detach\(\)`; 16 | 0R/5N: state detaches, scoped task moves or intentional retirement test |
| Blocking work in async | Clippy `disallowed_methods` in a named scope | High: stranded neighbors | `\b(?:thread::sleep\|std::fs::read\|std::net::TcpStream::connect)\(`; 43 | 0R/5N: worker or deliberately blocking test |
| Ordering stronger than necessary | Atomic inventory; no semantic strength lint | Medium: barriers/RMWs | `\b(?:SeqCst\|AcqRel)\b`; 214 | 0R/5N: imports, protocol operations and proof-selected orders |
| Relaxed publication flag | Atomic inventory; weak-memory controls | High: stale data | `\bstore\([^;]*\bRelaxed\b`; 46 | 0R/4N/1?: fixture/observer bookkeeping; timed flag needs its full synchronization path |
| Wake under lock | [Defect lint](defect-lints.md) | High: reentrant deadlock | `\.(?:wake\|wake_by_ref)\(\)`; 81 | 0R/4N/1?: callbacks, tests and a retirement; the text does not establish lock lifetime |
| Two clock reads | None; count one turn | Medium: steady overhead | `\b(?:Instant::now\|clock\.now)\(\)`; 153 | 0R/5N: separate functions, time accounting or fixture |
| Box pin in repeated work | Clippy `unnecessary_box_pin` | Medium: heap churn | `\bBox::pin\(`; 105 | 0R/5N: trait/task storage, shared state and fixture allocations |
| Formatting on a hot path | Clippy `disallowed_macros` in a named scope | Medium: heap/format cost | `\bformat!\(`; 95 | 0R/4N/1?: startup and diagnostic uses; demo request output needs cost evidence |
| Vector grows despite known length | Clippy `reserve_after_initialization` | Medium: heap churn | `\bVec::new\(\)`; 182 | 0R/4N/1?: unknown or lazy sizes; server aggregate needs a separately verified length and bound |
| Attacker keys or weak hasher | Clippy `disallowed_types` for named hashers | High: hash or key growth | `\bHashMap(?:::\|<)`; 17 | 0R/4N/1?: internal or test keys; demo address table needs an eviction/admission oracle |
| Narrow casts of lengths | Clippy `cast_possible_truncation` | High: wrong wire sizes | `(?:len\(\)\|size\|length) as u(?:8\|16\|32)\b`; 19 | 0R/4N/1?: bounded fields/fixtures; slab count needs its capacity invariant |
| Arithmetic on external sizes | Clippy `arithmetic_side_effects` | High: overflow and bad capacity | `\b(?:len\(\)\|length\|size\|capacity\(\))\s*[-+*]\s*\w`; 263 | 0R/4N/1?: proof expressions and local indices; one packed header offset needs its path predicate |
| Ignored writes | Clippy `unused_io_amount`, rustc `unused_must_use` | High: corrupted output | `let _ = .*\.(?:write\|write_all\|flush)\(`; 7 | 0R/3N/2?: stress diagnostics and best-effort alert; two WebSocket teardown flushes need their enclosing contract |
| Blocking Drop | None; completion test | High: hang | `impl(?:<[^>]*>)?\s+Drop for`; 213 | 0R/4N/1?: hostile control or bookkeeping releases; last-reference callback requires path evidence |
| Panicking Drop | None; panic containment test | High: abort on unwind | `\bpanic!\(`; 122 | 0R/5N: tests, assertions or configuration outside a destructor |
| Lock order | None; Loom or role type | High: deadlock | `\.lock\(\)\.unwrap\(\)`; 460 | 0R/4N/1?: model, one-guard code and test wrapper; one callback requires callee/role analysis |
| False sharing | None; field layout plus hardware comparison | Medium: contention | `\bAtomic(?:Usize\|U64\|U32\|Bool)\b`; 388 | 0R/4N/1?: imports, fixtures and isolated fields; monitor layout alone cannot give contention |
| Missing must-use on operation handle | Clippy `must_use_candidate` | High: silently dropped operation | `^\s*pub fn \w+.*->.*(?:JoinHandle\|Receipt\|Permit\|Sleep)`; 4 | 0R/4N: Future or Option result already marked by its type |
| Public future unexpectedly not Send | Clippy `future_not_send` or compile-time Send bound | High: breaks shared execution | `^\s*pub async fn\b`; 282 | 0R/0N/5?: public entry points alone establish neither the future bound nor whether it is promised |
| Large futures | Clippy `large_futures`, size assertion | Medium: stored moves | `\basync move\b`; 123 | 0R/0N/5?: five bodies with no emitted size evidence |
| Large stack frames | Clippy `large_stack_frames`, memassert | High: stack overflow | `\[0(?:u8)?;\s*(?:\d[\d_]{3,}\|[A-Z][A-Z_0-9]+)\]`; 45 | 0R/5N: fixture arrays and heap allocations; no production stack witness |
| Async without awaits | Clippy `unused_async` | Low: accidental async API | `^\s*(?:pub\(crate\) )?async fn\b`; 257 | 0R/5N: adapter trait or bodies with a wait |
| Discarded future | Clippy `let_underscore_future` | High: operation never runs | `let _ = .*\b(?:cancelled\|sleep\|read\|send\|flush)\(`; 35 | 0R/5N: synchronous sends or flush |
| Broad error erasure | Clippy `map_err_ignore` | Medium: diagnostics lost | `\.map_err\(\x7c_\x7c`; 43 | 0R/4N/1?: boundary conversions and intentional recovery; epoll error reporting needs separate review |
| Pending without future delivery | None; prove wake obligation | High: stalled task | `Poll::Pending\b`; 152 | 0R/2N/3?: fixture and explicit registering future; other wake paths need state evidence |
| Collection mutation runs a foreign destructor | None beyond the direct guarded-waker rule | High: reentry | `\.(?:retain\|clear)\(`; 82 | 0R/4N/1?: byte buffers, fixture and journal; cleared futures require an ownership trace |
| Unsafe block without a contract | Clippy `undocumented_unsafe_blocks`, TCB inventory | High: auditable boundary | `\bunsafe \{`; 8 | 0R/5N: selected existing wrapped/test unsafe sites have local safety text or a stated contract; not an inventory of all blocks |
| Forgotten reservation | Clippy `mem_forget` | High: permanently retained capacity | `\b(?:mem::forget\|forget)\(`; 40 | 0R/5N: method names, a deliberate model operation and ownership transfers |
| Index from a peer offset | Clippy `indexing_slicing`; checked boundary types | High: bounds panic | `\[[a-z][a-z_0-9]*\.\.[^\]]*\]`; 71 | 0R/4N/1?: prior bounds/fixture data; TLS prefix is a count contract, not proved by this probe |
| Unwrap of peer parse | Clippy `unwrap_used` | High: panic | `(?:parse\|from_utf8)\(.*\.unwrap\(`; 19 | 0R/5N: all samples are controlled fixtures |
| Fresh timeout in retry | [Refused lexical lint](defect-lints.md#tuning-and-disposition) | High: wait never expires | `\btimeout\(`; 63 | 0R/4N/1?: single operations and fixtures; Unix retry needs the enclosing time bound |
| Unchecked time subtraction | Clippy `unchecked_time_subtraction` | Medium: bad clock arithmetic | `\b(?:now\|deadline\|remaining)\s*-\s*\w`; 14 | 0R/4N/1?: proof/integer arithmetic; deadline precondition needs separate review |
| Single-byte I/O | Clippy `unbuffered_bytes` | Medium: calls per byte | `\.(?:bytes\|read_u8)\(\)`; 24 | 0R/5N: string or buffer bytes, not reader iteration |
| Clone only to wake | Clippy `waker_clone_wake` | Medium: refcount traffic | `\.clone\(\)\.wake\(\)`; 0 | No hit to judge |
| Whole-table scan per turn | None; count visits | Medium: cost grows with idle rows | `for .*\b(?:rows\|entries\|streams\|workers)\b`; 18 | 0R/4N/1?: setup and retirement, plus lookout scan that needs an actual per-turn baseline |
| No progress on nonempty I/O | None; scripted cursor test | High: loop or truncation | `\bOk\(0\)`; 45 | 0R/5N: fixture, EOF, empty fast path or explicit timeout |
| Ignored diagnostics on detached I/O | None; failure injection | Medium: loss of signal | `let _ = .*\.await`; 18 | 0R/4N/1?: timer races and best-effort cleanup; server conclusion needs the owning error path |
| Misconfigured accept flags | None; scoped check or native postcondition | High: blocking socket or extra setup calls | `\b(?:accept4\|acceptfrom_with\|TcpListener::accept)\b`; 3 | 0R/3N: facade, Linux flags together, and explicit non-Linux fallback |
| Write lock for read-only work | Clippy `readonly_write_lock` | Medium: contention | `\.write\(\)\.unwrap\(\)`; 0 | No hit to judge |
| Sensitive output | None; redacted type and output test | High: credentials in logs | `\b(?:Authorization\|Cookie\|Set-Cookie)\b`; 2 | 0R/2N: both controlled inputs, not logged fields |
| Spin with no backoff boundary | Clippy `missing_spin_loop` (hint only) | Medium: CPU/fairness | `\bspin_loop\(\)`; 2 | 0R/2N: bounded channel and executor probes |
| Heap work while locked | None; costlint sees named calls, not ordering | Medium: longer exclusion | `\b(?:Box::new\|Arc::new)\(`; 501 | 0R/4N/1?: setup and fixtures; driver allocation needs lock/role evidence |

First try narrowly scoped existing lints, then deterministic assertions with
real historical controls, then new Tree-sitter rules only for what those
cannot see. This quick screen refuses broad regex enforcement. It does not
score the narrower candidates or the existing compiler lints.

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

`assert_wakes!` under Ritsu's off-by-default `internals` feature measures the
change in one fixture observer's counter across a synchronous block. A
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
