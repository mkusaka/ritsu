# Defects that a machine should find next time

Two source conventions run in `quick` and `check.sh affected`: do not call a
waker with a named synchronous mutex guard live, and do not turn an explicit
`Interrupted` arm into `Ok`. They catch particular mistakes, not arbitrary
re-entry, cancellation, unbounded work or false success. The compiler, proof
and behavioral checks stay enabled. No runtime dependency or compiler plugin
was added. The [recall follow-up](defect-lints-recall.md) compares the new HTTP
cancellation cases and a typed receipt. The [finding guard inventory](finding-guards.md)
tracks these source rules alongside the checks for the classes they miss.

## Bar fixed before the detector runs

The mandatory historical source pairs were `accc8b1b` (`Timers::renew` clones
a foreign waker with the store locked) and `e9348ad1` (`Outbound` turns an
interrupted write into success). Find each in its parent and not at the fixed
site. The third, exploratory pair was `d8625f91` (a restarted relative write
deadline). The checked-in [corpus](../scripts/fixtures/defect-lints.rs) requires
all three direct guarded calls and both interrupted-to-success forms, and no
hits on unlocked calls, an outer versus inner lock mix-up after release,
comments/literals or bounded retry and propagation. The outer-lock test
expects a hit because only the inner lock was released. Require zero false
alarms on the fixed sites and current tree, at most 10% across all judged
reports, and diagnostics with the place, reason and next edit. Unknown is
not a pass. The scan must take at most 5 s per workspace, excluding builds,
on macOS and Linux, x86-64 and ARM64. Compiler trials use stable 1.101.0 or
state the pinned nightly; the source scan runs in a checkout-local Python
venv with the same Tree-sitter frontend pinned by the cost lane.

## What failed

This is a lower bound, not a census. The starting tree was `22983cfe`.
The [decisions](decisions.md), [runtime audit](security-runtime.md),
[protocol audit](security-protocols.md), [principles](principles.md),
[performance diagnosis](performance-guide.md), [engineering log](progress.md)
and the production and fixture fix diffs identify the cases below. Count
one obligation at one site once; a follow-up for the same obligation and
multiple external advisory rows do not add counts. Count bad prototype and
test code, but not unsupported platforms, theoretical controls, known open
limits, downstream library bugs or failed throughput hypotheses. The new
model shelf fix is recorded separately below.

| Class | Count | Historical fixes (short Git IDs; first two illustrate the class) | Tool and verdict |
| --- | ---: | --- | --- |
| Foreign code under a lock or with work/role held | 10 | `accc8b1b` timer clone; `5cf642d5` destructor inside waiter-table cleanup; `06c5b0f9`, `2ef58df7`, `fd5a2cc6`, `e356b8f5`, `aae26d9a`, `dd7ec4d8`, `91c1ca75`, `7e919f5c` | Clippy's await lints concern suspension, not synchronous vtables; keep guarded-waker and the hostile callback tests. |
| Incomplete I/O reported as success | 3 | `e9348ad1` interrupted output; `1f08d75b` tunnel returned before flush; `ab89d06e` body suffix returned as the whole body | Keep interrupted-success; Clippy's unused-amount check does not follow a transport receipt or recognize a missing flush. |
| A seat/observer survives one exit | 5 | `36a7139b` reentrant refund during replacement; `4caec75e` abandoned join retains its observer; `e59697ab`, `4c60c1a5`, `0fd6723b` | Rustc and Clippy catch some discarded values, not the missing protocol transition; test cancellation/error paths with a credit oracle. |
| State mutated before a fallible/cancellable operation or before its outcome is known | 3 | `ff2dcb7f` retry behind lost request bytes; `2569f7ba` a refused page leaves an old offset; `177249de` | Keep fault-injected poll histories and typed commit/rollback; an `await` search alone is not enough. |
| Lost delivery between checks or while going to sleep | 4 | `c0e0f232` earlier timer missed during a scan; `f8c52a8b` a saturated notification lost its next edge; `b95f2768`, `d1b11ddb` | Loom fits the scan with an explicit oracle, not the kernel counter; retain the native regression for the latter. |
| Missing work bound per turn | 5 | `221d05e5` immediate read retries spend no effective budget; `0479f939` record work not charged by bytes alone; `0bdebca5`, `32f659d0`, `7d7dc986` | Script the immediately ready operations and count work; `large_futures` measures storage, not fairness. |
| Live collections or counts can outgrow the intended admission | 3 | `275a0097` request body default left unlimited; `2e70b3e2` checkout and retirement temporarily lose the pool charge; `657d14e0` departed reader still pins broadcast history | Stateful exact-bound and drop tests; a collection type or a `push` call alone establishes no peer limit. |
| Interruptions mistaken for readiness/timeout, or per-attempt limits renew forever | 7 | `be50f3ee` self-wake was mistaken for idle input; `d8625f91` a fresh write timer per retry; `fa7d8d25`, `a47a9963`, `b0126937`, `23d3e3b3`, `cdc5cb35` | Shuttle and scripted I/O need the timeout and observation oracle. Reject the lexical timeout trial below. |
| Unwind, stale identity or invalid arithmetic | 5 | `9e75d774` read of wrapper via shared reference invalidates the pinned future's borrow; `616cfb16` late handle reaches the next local task; `b54a3f51`, `a19cd0f9`, `417bef71` | Miri caught the first kind in the historical log; identity and bounds need a witness, not just a successful interpreter run. |
| Parser policy differs between accepting paths | 2 | `abfa8761` handshake versus HTTP target policy; `e52421ff` inconsistent trailer rule | Shared validated types plus paired acceptance tests, not a lexical check for an error branch. |
| Fixture did not exercise the intended cut | 3 | `60ea92eb` lookout fixture races the park; `0409df63` failed-notification fixture does not hold its worker; `c2a56984` sampled mutant missed by chance | Use explicit negative controls; mutation tooling measures assertion sensitivity, not source correctness. |

Total: 50 historical obligations in this inventory. No demonstrated historical
match was counted for an atomic weaker than its comment alone or a pure
unbounded loop under a lock; related cases are charged to their actual failed
obligations above, e.g. callbacks in queue cleanup or unchecked work per turn.
The [atomic inventory](../scripts/checkers/atomics.py) and the established
[weak-memory controls](checkers.md#five-positive-checks-and-five-controls)
carry evidence for planted order changes, not a count of shipped regressions.

## Compare tools on the same question

A syntax/control run is not a source replay. A model pass without the old
behavior and its distinguishing assertion is not evidence of detection.

| Tool and version | Observed result or explicit gap | Decision |
| --- | --- | --- |
| rustc 1.101.0 / Clippy 0.1.101 | `cargo +stable clippy -p PACKAGE --lib --locked` with the lints in this row enabled: all six archive builds for `accc8b1b`, `e9348ad1` and `d8625f91` and both current builds exited 0; none flagged the three target sites. Compile-only corpus: 0/5, plus two unrelated warnings for one discarded boolean (`let_underscore_must_use` and `let_underscore_untyped`). Positive controls reported `await_holding_lock`, `await_holding_refcell_ref`, `mem_forget` for a `Drop` guard, `let_underscore_future`, `let_underscore_lock`, `unused_io_amount`, `invalid_atomic_ordering` and `large_futures` (25,002 bytes). Neither `await_holding_invalid_type`, `let_underscore_drop` nor either `significant_drop` lint caught the targets; the latter reports other sites, including the fixed `Timers::renew` scrutinee on today's tree. | Keep defaults. An invalid ordering diagnostic rejects an unsupported operation/ordering pair, not a weaker legal ordering. |
| Dylint 6.8.0 / [published examples](https://trailofbits.github.io/dylint/examples/) | The released CLI ran. Running the pinned `await_holding_span_guard` library stopped before checking (exit 1): `nightly-2026-11-12` with `rustc-dev` and LLVM tools was not installed. The pinned catalog also includes `non_local_effect_before_unhandled_error`, the relevant reference for ordered side effects. | Unknown for these defects; no adoption credit. |
| CodeQL 2.25.4, `rust-queries` 0.1.26 | The latest pack (0.1.48) failed to download with this CLI (exit 2). The pinned pack extracted the compile-only corpus without errors; 36 queries loaded and analysis exported SARIF with no findings (0/5). This is not a historical package replay. | No evidence to adopt the stock pack for these rules. |
| Semgrep CE 1.150.0 | `scan --metrics=off --config p/rust` ran 11 rules on the corpus and the two archived source pairs (5 files, ~100% parsed, 2.12 s): no findings. A local `pattern-inside` lock / clone-or-wake rule found the timer clone but also the clone after the scoped match in the fixed file and missed all three guarded corpus sites. A local regex found both interrupted corpus faults and the old arm but falsely matched the raw-string look-alike. Both runs exited 0; that does not mean detection passed. | Reject those reference rules; the source check tracks binding scope and blanks literals. No upstream rule code was copied. |
| Miri 0.1.0 (`543beefebe`) | `cargo +nightly miri test` on a scratch copy of the corpus executed a guarded no-op clone and the interrupted write with its result ignored (0); adding an `is_err()` assertion failed at `interrupted output reported success` (101), not an interpreter memory violation. The [aliasing repair](https://github.com/mkusaka/ritsu/commit/9e75d774) separately records a historical discovery, not rerun here. | Keep the existing Miri memory checks; the behavioral oracle, not the interpreter, distinguishes this interrupted result. |
| Loom 0.7.3 and Shuttle 0.9.12 | At `c0e0f232`, `cargo +stable test --locked -p ritsu-core-proto --test alarm_loom registration_during_scan -- --exact` passed; restoring the older comparison for the two modeled timers failed the armed-time assertion (101). At `22983cfe`, `cargo +stable test --locked -p ritsu-check --test idle_probe` passed both tests; substituting the historical single-poll cut in the positive test failed `missed data or EOF` (101). | Use for lost wake and interrupted observation with those oracles, not as source lints. Neither models native delivery. |
| cargo-mutants 27.1.0 | `cargo +stable mutants --list --json` on the compile-only corpus generated 23 mutations (16 whole-function values, four guard changes, two operators and one arm); none moves a waker call across a lock. Listing generates faults, not detection results. No full campaign in this lane. | Keep the [mutation gates](checking.md#mutations-on-a-push) to test assertion sensitivity, not as source correctness lints. |

## Tuning and disposition

| Round | Historical observations | Present tree and controls | Time / outcome |
| --- | --- | --- | --- |
| 0: same function text | Waker and lock words deliberately over-approximated lifetime | 16/16 false: eight ordinary block-scope cases, five lock temporaries ending at `;`, two explicit unlocks, and one batch callback after extracting its batch. No `Interrupted => Ok` hit on the current tree. | 0.94 s; reject same-function coincidence. |
| 1: lexical guard lifetime | `accc8b1b` timer and the three guarded-clone sites removed in `2ef58df7`; `e9348ad1` and its preceding `ca460e80` form | Three hits: `runtime/reply.rs::begin` and `runtime.rs::dispatch` use internal wakers; `ritsu-check::Held::take` really prepared a foreign waker while locked. | 1.21 s; fix the shelf separately, narrow clone findings. |
| 2: narrow clones and keep real releases | Same four pairs in a set of 43 archived fix comparisons (six disappearing reports); `ca460e80` moves the same mistaken success to a new form, so is not a second solved defect. `2ef58df7` also moves the sender poll; the checker does not diagnose that poll. | 5/5 required corpus findings, no extra reports; zero reports on current source after the separate shelf repair. The three earlier hits were judged individually, not silently put on an allowlist. | 2.30 s once; retained candidate. |
| 3: cheap file prefilter; timeout trial in parallel | Retained rules unchanged. Timeout trial caught `d8625f91` but also flagged the recomputed remaining duration at `b194286d`; it missed `b0126937` where resetting progress was in another function. | Retained corpus and current output unchanged. Timeout trial: one actionable of two reports (50% false), no current hits. A variable-name exception would not recognize residual time. | Lexical scan 0.45–0.56 s in three runs on macOS ARM64. |
| 4: use the cost lane's Tree-sitter frontend | The same archived target diagnostics, now with a distinct binding for a shadowed guard. | Six planted reports and no extra reports; zero current-tree reports. An unparsed candidate outside a macro is a separate failure, not a pass. | 0.60 s on macOS ARM64 before hosted timing. Stop tuning locally; cross-platform timing waits for full Checks. |

The shelf repair (`81d97236`) is in the model/test support crate, not a
network path. Its test substitutes an ordinary closure and asserts that it
can take the shelf lock when the preparation runs. The isolated test failed
with that assertion before the move (101), then passed (0), and also checked
that a later item can be taken. Preparing the clone even on a ready take is
acceptable in model bookkeeping. This is a test of that handoff, not a
proof about scheduler callbacks.

For the historical scan, take each named fix's version and its first parent
with `git show REV:PATH` into scratch files; use the changed production `.rs`
paths from `git diff-tree --no-commit-id --name-only -r REV`. Run
`.tools/source-lints/bin/python scripts/defect-lints.py` on each side after
`bash scripts/bootstrap.sh --source-lints`, compare the rule plus source line
(not line number), and judge the vanished report against the actual fix.
For example, use `crates/ritsu-core-proto/src/timers.rs` at `accc8b1b` and
`crates/ritsu-ws/src/session.rs` at `e9348ad1`. Do not run the reverted
network code. To reproduce the current gate and timings run
`bash scripts/check.sh defect-lints`. A full manual Checks dispatch runs
that command with a 5 s deadline on all four host labels after setup. The
[optional cost screen](https://github.com/mkusaka/ritsu/blob/bffb3334275f6983c1ccf3d326bc334e0c054d162e9c1e96a44b7936aed9cb1c/docs/static-cost-checks.md#replay)
uses the same Tree-sitter 0.25.2 and Rust grammar 0.24.2; no second
source-lint crate, artifact decoder or cost policy is introduced here.

## Prefer a type when it can say more

A scoped helper that returns a retired waker or a prepared notification
makes the release visible at the caller; a more powerful design would
require a non-copyable delivery capability unavailable while a runtime role
or lock is held. Rust cannot certify that about arbitrary std mutexes or
trait calls. Use an owned linear guard with `Drop` for seats/credits and a
`#[must_use]` receipt for queued write progress or deferred notification;
`mem::forget` can still defeat RAII. An explicit `Interrupted`/`Pending` versus
`Committed` outcome and a checked cursor prevent converting a non-event to
success by construction. Bounded admission and a debit token beat trying to
infer limits from container names. No new public type ships in this lane.

The source rules deliberately do not resolve arbitrary types, aliases,
trait callbacks, indirect call graphs, Rust macro expansion or control flow.
Macro token trees are opaque, including Verus specification syntax.
They can miss private clones, role transfers, temporary/special locks,
implicit destruction, and errors converted through wrapper dataflow.
Do not promote a broader gate until another concrete historical pair and
its safe look-alike can both be distinguished.
