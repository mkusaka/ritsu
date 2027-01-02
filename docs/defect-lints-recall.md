# Defect lint recall: callback boundaries and HTTP output

This follow-up preserves the original [source gate](defect-lints.md). The
old [full Checks run](https://github.com/mkusaka/ritsu/actions/runs/53270039461)
is for `1fec6027`, not this branch. Both hosted Linux parser jobs passed;
macOS ARM64 selected Python 3.15 and failed to install the pinned wheel.
The successor pins Python 3.13 in the platform and quick jobs without
changing the parser pins, corpus or five-second budget. No callback-analysis
witness changes runtime code or proves a lock/role invariant.

## Bar set before the replay

Use the ten callback fix parents and matched fixed versions from the
[initial inventory](defect-lints.md#what-failed). Credit a hit only when it
locates the callback and the actual live guard or role across the call path;
a disappearing adjacent diagnostic or an unresolved edge is not a hit. To
adopt, require at least **8/10** historical pairs and at least **50%** of
emitted current-tree reports actionable by manual review. Analyze the three
older incomplete-success pairs and the two exact new HTTP pairs. Both new
replays must flag the right pre-fix route and clear it after its own fix.
Stop after two rounds without progress; do not start the eight cancellation
and credit cases unless the callback target passes. Use the same pinned
Tree-sitter frontend as [static cost checks](https://github.com/mkusaka/ritsu/blob/bffb3334275f6983c1ccf3d326bc334e0c054d162e9c1e96a44b7936aed9cb1c/docs/static-cost-checks.md#replay).
Do not execute reverted network code.

## HTTP output: keep the preflight rule as a narrow audit

An HTTP/1 `Sending` value owns logical framing and lengths; it does not
prove that the transport has emitted what it debited. `Transport::send`
marks the stream interrupted before a write can suspend; only completion
clears that mark. `Core::finish` may skip a trailing write, and `Core::write`
may discard HEAD body bytes without writing. Both must check output health
*before* a route that can report success without visiting the transport.
The source trial checks that ordering for `Core` routes calling
`self.sending.debit()` or `.finish()`. A late check, or one before another
await, is not a witness; a direct `send().await?` or `flush().await?` can
supply a new observation. It does not infer receipts across helpers,
aliases, H2, or future layout.

| Archived comparison | Existing `Interrupted => Ok` rule | HTTP/1 preflight audit |
| --- | --- | --- |
| `e9348ad1` | Over → quiet: explicit arm | Not an HTTP/1 server route |
| `1f08d75b` | Quiet → quiet | Not found → not found: upload completion and flush in the client |
| `ab89d06e` | Quiet → quiet | Not found → not found: a prefix lost during body collection |
| `ae0e1840` | Quiet → quiet | Finish over → pass; the unrelated HEAD path remains over |
| `8e9a6882` | Quiet → quiet | HEAD write over → pass; finish remains pass |

The first audit used literal receiver text and found only finish: the
HEAD debit spells its receiver across lines. The second uses parsed field
identity and finds both. This is **3/5** at the actual repaired sites,
including both new cases, not a generic incomplete-I/O detector. The HEAD case is still reported at
`d792c9bf`, the main snapshot used here; the fully repaired `8e9a6882` file
passes both checks. `--http-output allow` (default) leaves the original
source checks alone. Select `warn` for an audit without gating or `deny` for
an exit status. The four dispositions are `pass`, `over`, `inconclusive`
(unparsed input), and `not found`. A `pass` only confirms the recognizable
preflight, not a correct wire trace. `deny` exits 1 for over and 2 for
inconclusive/not found; neither unknown outcome is a pass.

To replay, use `git show REV:crates/ritsu-http/src/server.rs` for each side
in scratch, and run `.tools/source-lints/bin/python scripts/defect-lints.py
--http-output deny PATH` from the checkout. The stable fixture tests also
reject the post-operation and pre-await-only look-alikes. This optional
policy does not gate a branch that lacks either fix.

### Typed completion receipt trial

The standalone [receipt control](../scripts/fixtures/http-output-receipt.rs)
marks an attempt uncommitted before suspension, then mints a private,
borrowed receipt only once the whole write-and-flush future succeeds. Fresh
and cancelled output cannot mint it. The [compile-fail control](../scripts/fixtures/http-output-receipt-reject.rs)
checks both a forged receipt (private constructor, E0423) and reuse across
another write (overlapping mutable borrow, E0499). With stable 1.101.0,
`rustc --edition 2021 --test` and the execution of the standalone positive
control returned 0; `rustc --edition 2021 --crate-type lib --emit metadata`
on the negative control returned 1 for both reasons. No socket code ran.

A production receipt would derive from real prefix accounting *and* the
flush result, not simply from a successful call to `write`. It should bind
the transport to its matching framing state, preserve the existing poisoned
state and recoverable unstarted operations, and handle response modes that
never send a body but still send a head. The test does not show that the
HTTP implementation mints this correctly. For production, this is a better
long-term boundary than matching a boolean check: it closes newly added
no-output routes by construction if those routes take the receipt. Do not
replace the existing proof links, low-cost preflight, or API on the strength
of the fixture alone.

## Callback analysis: compiler witnesses are not a role model

Dylint 6.8.0 ran with its pinned `nightly-2026-11-12` (1.102.0-nightly,
`3ef0c22cd`), `rustc-dev`, and LLVM tools in a checkout-local rustup home.
The published `await_holding_span_guard` and
`non_local_effect_before_unhandled_error` both exited 0: each emitted one
warning on its positive control (a `tracing` span across await, and an
ignored error after mutable state changed), and neither diagnosed the
synchronous guarded callback or interrupted-success controls. Running
both published libraries on the full `accc8b1b` parent and fix also exited
0; the side-effect lint's same five warnings (marks, two process methods,
runtime finish and driver add) did not point to either waker mechanism.
These are useful neighboring rules, not detectors for the callback obligation. The
first invocation with a nightly-only home failed because Dylint also
resolves packages using stable Cargo; a local link to the existing stable
toolchain supplied it without a global install.

The scratch MIR experiment used `cargo check --locked -p PACKAGE` on each
archived first parent and fix, on Linux x86-64 for the epoll registration
and macOS ARM64 for the other library versions. The fixture commit was
checked with `--test kept`, not executed. A rustc wrapper appended
`,mir` to the selected crate's `--emit` and used `-Zmir-include-spans=yes`.
Ordinary check metadata did not have the optimized dependency MIR; the
successful retry added `RUSTFLAGS=-Zalways-encode-mir=yes`. Reusing a
native package clean for a cross-target comparison left an identical Linux
pair; that artifact pair has no evidential value. Cleaning the Linux target
and checking each side emitted distinct MIR, with `&T` versus `BorrowedFd`
at the epoll call. The exact `e356b8f5` parent did not compile because of
stale `Queue.live` references in `inspect.rs`. Using only the fixed
inspection file in scratch also failed because the old roll had no iterator.
Neither error is a callback detection.

The probe followed basic-block edges with distinct live-guard sets and
summarized a uniquely resolved callee by an effect reachable in its MIR.
It reported an `over` candidate only with a named leaf (including waker
virtual calls, caller closure/trait calls, collection or explicit drop,
and explicit panic-hook paths). The first pass was insensitive to caller
type substitutions, relevant conditional states, and function boundaries
where the guard is lent or embedded in a closure. Values that can contain
an unpublished runnable were tried separately as *inconclusive* roles:
being owned does not establish that the value was obliged to become visible
before a callback. A non-resolved call or role cannot establish `pass`.

| Round | Refinement | Historical recall and current effect |
| --- | --- | --- |
| 1 | Normal CFG guard lives and transitive direct call targets | **1/10**: timer and readiness closure boundaries; nearby TLS clone/drop reports do not prove the sender-poll fault. |
| 2 | Container destructor, panic hook and known fd-adapter effects | **3/10**: added both fixture `retain` cuts (one obligation) and epoll `AsFd`; callee cleanup paths still obscure the waiter-table comparison. |
| 3 | Resolve selected immediate closures; accept generic trait effects as candidates | **4/10**: added the old TLS sender poll through its dynamic future under the sender guard. |
| 4 | Summarize normal paths and distinguish guard moved into a callee | **5/10**: added the waiter-table `clear()` and cleared that report on its fixed normal path. |
| 5 | Track owned or optional runnables as possible unpublished work | **5/10**: 22 extra prototype reports at the current revision; none establishes a new historical obligation. |
| 6 | Keep a runnable candidate only with a traced waker leaf | **5/10**: removed those 22 candidates without adding any correctly localized historical fault. Stop; two rounds added no recall. |

| Historical pair | Presence at the actual old boundary and absence after its fix |
| --- | --- |
| `accc8b1b` | Hit: direct timer `Waker::clone` and both live readiness guards reaching the caller-supplied constructor. |
| `5cf642d5` | Hit: `wait_alone` reaches generic `VecDeque::clear` through `Table::put_alone`; the same normal path no longer drops the other waiters after the fix. |
| `06c5b0f9` | Hit on the distinct Linux pair: old `epoll::add` calls the caller's `AsFd` with the table held; fixed uses an already borrowed descriptor. |
| `2ef58df7` | Hit: the old sender mutex is held along `poll_flush`/`poll_close` into a dynamic future; the fixed sender is lent before it is polled. Nearby clone reports alone did not count. |
| `fd5a2cc6` | Hit: both guarded `retain` calls removed a `Waker`; the fixed call returns the removed value and retires it out of the lock. |
| `e356b8f5` | Inconclusive: parent and inspection-only accommodation both stopped on build errors (101); shutdown/notification ordering is not a MIR guard fact. |
| `aae26d9a` | Miss: knowing a runnable local might be owned did not distinguish publishing it before looking for events from holding it across the look. |
| `dd7ec4d8` | Miss: a timed shutdown ran notifications on its caller after release; no mutex ownership distinguished that caller from a notification thread. |
| `91c1ca75` | Miss: the callback was allowed, but happened before the finished task published its result. |
| `7e919f5c` | Miss: a nearby `poll_once` destructor report is not the check/use budget race; the exact old receiver checked readiness under the lock and called `poll_available` after that check. |

At `d792c9bf` the final screen emitted **86 distinct** candidates: macOS
55 fixed runtime, 15 moving core, 10 TLS adapter and one model fixture;
Linux added five distinct fixed-runtime path/effect combinations. I checked
the caller and selected leaf for each. None was confirmed as a new
actionable callback violation on the evidence the probe gave:

| Reviewed group | Count | Why these did not establish the violation |
| --- | ---: | --- |
| Caller-closure paths | 23 | The conversion, queue or timer action is internal at the traced site, or the analyzer never established the actual closure instantiation. For example `try_send_with` packs a job, not calls it. |
| Destructor paths | 36 | They include returned retirees, assignments to known empty slots, opaque generic drop, and unresolved alternatives; a result that contains an old waker is not a destructor receipt. The four Linux-only paths carry `Weak<Interest>`, not a last live payload. The `Watch` adapters merit separate contract review, not a claim from an unrelated `drop` summary. |
| Trait-call paths | 17 | They include built-in ordering, private implementations (e.g. task kind and reservation), TLS session operations and unresolved generic instances; a trait slot alone does not identify a foreign implementation. |
| Waker paths | 5 | The reply clone uses an internal owner waker, two condition variable calls are mismatched summary targets, the model fixture clone needs caller provenance, and the initial readiness edge has no observers. |
| Explicit panic paths | 5 | The graph reaches invariant-failure arms (including Linux reactor stop); it does not show those arms reachable under a valid protocol. This does not certify that assertions or panic hooks are safe under locks. |

This is a failure of the precision bar, not evidence that the tree is free
of callback bugs. Both matrix limits matter: smaller, type-resolved
diagnostics would not make absent role obligations appear. Do not use the
MIR trial as a gate and do not start the eight other cases. To revisit,
first make the runnable publication right, the bounded caller's right not
to run notifications, and the order of publishing a task result explicit,
then check one role at a time.

## A token for calling foreign code would change runtime ownership

A scoped lock API could borrow a non-copyable, execution-local capability
so a **runtime-owned** waker cannot be invoked through that API before the
guard is dropped. A zero-sized token can in principle disappear after
inlining; making the token exclusive across the design is the larger cost.
Covering the affected paths means changing readiness, timers, admission,
shutdown and the scheduler's private work handoff. A standard `Waker` can
be saved or cloned through `Context`, and Rust automatically calls `Drop`
and the panic hook independently of that token. Neither `Future::poll`
nor external `AsyncRead`/`AsyncWrite` implementations accept a token. So
an API for runtime-controlled callbacks would still need to move out
foreign values before unlock, keep panic/unwind cleanup correct, and treat
foreign trait calls as a separate boundary.

In the hot loop a direct deferred wake can move the existing `Waker` into a
single slot; multi-wake delivery needs bounded staged storage and may add
copies, allocations or queue publications. Cloning before a lock can also
cost a vtable call on a path that formerly used `will_wake` without cloning.
A separate notification on timed shutdown can require a thread or queue.
Need paired wake/clone counts, queue size and worker help/tail checks, plus
proofs that the release and publish happen before delivery. No runtime
capability type or performance change was built here.
