# Defect lint recall: callback boundaries and HTTP output

This follow-up preserves the original [source gate](defect-lints.md). The
old [full Checks run](https://github.com/mkusaka/ritsu/actions/runs/53270039461)
is for `1fec6027`, not this branch. No callback-analysis witness changes
runtime code or claims a proof of a lock/role invariant.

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
