# Which checker should run next?

**Check production code with independent methods, even when the claims overlap.**
The 31 December policy supersedes the cost ranking below as a reason to
exclude tools. Run all four [deductive jobs](#independent-rust-contracts) in
full Checks. Keep the interrupted-read
schedule and fragmented WebSocket comparison in the existing `stable` suite,
the notification proof and its negative control in `weak-even`, and Kani on
Sundays in [Deep checks](../.github/workflows/deep-checks.yml). The adaptive
lookout comparison is manual: the two revisions are not ancestors of every
checkout. No new tool, download or test suite in `check.sh affected`.
An installed weak verifier can check the changed root there as usual.

At `952b045c` the [gap list](proof-gaps.txt) has 106 direct, 16 no-proof,
16 no-production, six model-only and three no-source entries. Those are
**relationships**, not counts of bugs or assumptions. Require each new
checker to reject a specific wrong implementation and have a repeatable
positive case. A second proof of the same statement is useful. Count
past defects by the smallest distinguishing observation, not by how many
engines could execute a failing assertion. Require hosted-runner evidence
below 60 seconds before proposing a new affected check.

## Ranking from ten fixes

The sample deliberately includes kernel behavior, callbacks and protocol
failures. It is not a random estimate of detection rates. The numbers below
are **inferred opportunities**, not historical tool wins. References are to
[decisions](decisions.md) and the [engineering log](progress.md). The last
column names the extra stimulus or oracle; without it even a perfect search
can miss the bug.

| # | Fix and failure | Best check | Distinguishing execution and why other checks miss it |
| --- | --- | --- | --- |
| 1 | `c0e0f232` 0337, new timer minimum missed | Loom | `registration_during_scan`: install in the store already scanned and cancel the earlier minimum in another. The armed time must cover the survivor. Checking one insertion cannot establish this. The log reports red then green. |
| 2 | `36a7139b` 0373, refunded ticket parked | Callback simulation + Loom | Drop the last old waker, return the seat and panic in its replacement. Require service or a live binding. A noop waker or a history ending at unlock hides the refund. |
| 3 | `e59697ab` 0373, scope observer stranded the same admission | Callback simulation at the outer poll | Put that last clone in the close observer. Return after the inner decision, then check the next wake. The room-only model cannot reach the drop. |
| 4 | `38cdf579` 0370, ready receive timed out | Scripted poll + virtual time | Drain 100 ready messages with zero timeout and budget 64. Distinguish budget deferral from waiting. More threads do not create the budget cut. |
| 5 | `580800b8` 0363, half-close stopped upload | Scripted duplex peer | End peer output but continue reading the request. Require the remaining bytes, not a successful read. No malformed frame is needed. |
| 6 | `ab89d06e` 0364, suffix accepted as a full body | Stateful property | Fail after consuming `abc` of `abcdef`, then collect again. A one-shot decoder has no second result to compare. |
| 7 | `ff2dcb7f` 0367, failed request reopened | Stateful property | Limit collection to one byte of a two-byte chunk; retry and ask for trailers. Distinguish failure *before* taking bytes. A parser proof does not cover the wrapper. |
| 8 | `1f08d75b` client completion after early input, tunnel before flush | Scripted duplex peer | Accept all writes, suspend the first flush and answer early. Require flush completion before handoff. An unbuffered peer makes the two observations equal. |
| 9 | `f8c52a8b` 0358, saturated eventfd lost its edge | Native Linux regression | Preload `u64::MAX - 1`, consume the edge, notify and count the next event. A simulated bell only checks the rules we gave it. |
| 10 | `221d05e5` 0368, interrupted reads monopolized a poll | Scripted poll + Shuttle | Supply more interruptions than the budget and bound attempts before returning Pending; also check one unconstrained attempt. A timed test without fault injection need never interrupt. |

How to read across **all** the candidates below: these are the rows where
we would use each engine, not claims that it cannot execute other tests.
An omitted row gets no credit. Cost includes the work to supply the missing
oracle and maintain the link to Rust, not just execution time.

1. **Deterministic simulation and stateful proptest**: scripts for 2–8 and
   10 (eight); generate and shrink the operation sequences for 4–8 and 10
   (six overlapping). Bolero could drive the same six but would duplicate
   the existing generators and fuzz targets. One native test for 9 is
   indispensable. Keep both real platforms for kernel assumptions.
2. **Loom and Shuttle**: Loom for 1–2, Shuttle for 1–3 and 10 if supplied
   the callbacks, clock and retry bound. Prefer DFS for small cuts, seeded
   stalls for the composed driver. Model search grows with shared steps;
   replay before increasing a bound. Lincheck-style histories can test 2–3
   only with registration, refund and pending rights in the specification.
3. **Proofs and independent implementation checks**: keep iRC11 for
   publication, Miri for aliasing, TSan for races and Kani for bit-precise
   pointer and arithmetic checks. **Zero direct hits** for those properties
   in these ten: none requires UB, a data race or a relaxed observation.
   Kani could encode the finite steps of 4, 6 and 7, but not cheaply with
   the real driver. Do not trade memory safety checks for more seeds.
4. **Design-only or overlapping checks**: TLC/Apalache, P and Stateright
   can encode 1–3; the callback or split scan must be explicit. GenMC and
   herd7 add no missing ordering explanation to 1, whose bad order is SC.
   Creusot, Flux, Prusti and Aeneas need new specifications or translations
   for 4, 6 and 7. No automatic hit for any of these, careful or ASan.
   Mutants test the **tests**, not the old release: removing the recheck in
   2–3 or flush in 8 is useful only with the distinguishing schedule. Keep
   the existing rotating jobs; do not add a second mutation gate.

## Five positive checks and five controls

These are checker outputs, not performance measurements. Elapsed values are
what the individual tools printed on one run, excluding provisioning and
queueing; use Actions for comparisons. Only the lookout test compiles both
historical implementations. The ten-fix table above is separate.

| Check and command from the root | Domain, successful run and deliberate fault |
| --- | --- |
| [Shuttle](../crates/ritsu-check/tests/idle_probe.rs) `cargo +stable test --locked -p ritsu-check --test idle_probe -- --nocapture` | DFS, one reader, one close thread, 0–2 interruptions and at most two polls of one pinned `append_some`. Two tests passed (0.01 s); dropping after one poll failed `missed data or EOF` with `None` instead of `Some(0)`. Uses the actual `now`, cooperative retry and default append, not a TLS or OS model. |
| [Loom](../scripts/checkers/lookout.rs) `bash scripts/checkers/lookout.sh` | One writer advances the turn twice, two relaxed samples, work available, a sleeper assumed, initial slow cadence. `b2a223ef` kept the next tick fast after two retries. `5dd71570` passed (four two-retry executions, 0.01 s); deleting `!self.confirming` in a copy failed `retry renewed fast mode`. This checks `waiting_work`, `sampled` and `millis`, not clocks, worker service or performance. Requires those Git objects. |
| [proptest](../crates/ritsu-ws/src/frame/mask.rs) `PROPTEST_RNG_SEED=7103 cargo +stable test --locked -p ritsu-ws --lib frame::mask::tests` | Two tests passed (0.01 s). Default 256 generated cases: arbitrary four-byte key, `usize` offset, existing prefix, 1–8 pieces of 0–65 bytes. Compare the complete result to one Verus-checked `apply_mask`. Reversing complete blocks in the trusted iterator failed on the first case and shrank to 32 bytes, last byte 1, zero key and offset. Both paths share XOR and key rotation; not an independent proof of those. |
| [Kani](../scripts/checkers/task_cell.rs) `bash scripts/checkers/task-cell.sh` | Kani 0.69.0, CBMC 6.11.0, two native `Cell<Option<u32>>` slots, either index, arbitrary old values and replacement, one owner at a time, four replacements including two clears. No unbounded loop. 0/266 failed, six unreachable (0.82 s verifier output). `value.add(1)` instead of `value` in `Owned::with` failed `pointer outside object bounds`. Unsupported caller location and foreign call reported; no reachable unsupported operation passed as checked. |
| [iRC11](../crates/verus-memory/irc11/core_token.rs) `python3 scripts/run-proofs.py --fresh crates/verus-memory/irc11/core_token.rs` with `IRC11_VERUS` per [memory](memory.md) | 26 verified (5.19 s). One parked seat, any nonempty finite run of sets, one take. `--cfg weak_take` on the root failed exactly `q[last].end.contains(q[i].start)` (25 verified, one error). [Visibility suite](../scripts/memory.sh) checks that diagnostic. A rejected proof is not a concrete stale read. |

**Idle is an observation, not a guarantee.** The base client polls once.
`4c4b9cca` polls the same read twice. The test composes the same two polls
below the transport; it does not claim the base caller was changed. A second
consecutive interruption still gives `None` and no bytes, **not evidence of
an empty socket**. The earlier allowance in `51bfdaa7` refused reuse in that
case. See the qualification in `27b8cd8d`. Never infer safe replay of a
request merely from this result.

**Scope of the proof.** The new root runs the production `token::set` and
`take` with one-operation adapters. Given adjacent successful RMWs in one
modification order, it checks the old and new words, only the first ring,
and visibility of every publisher's starting view after take. It retains
only AcqRel from the requested SeqCst swaps. The supplied history, location
identity, connection to `marks.rs` and actual bell delivery remain premises.
It does not authorize weakening the two-location sleep handshake.

**Effort and control reproduction.** The 21-line standalone Kani harness
includes the native pointer wrapper directly. The [rights proof](../crates/ritsu-core-proto/proofs/task_rights.rs)
uses PCell instead and proves exclusive access across owners, not that pointer
conversion. Kani does not prove the right to call `Owned::new`, real `Waker`
drop, pinning, layout for other payloads or cross-thread operation. No new
crate dependency. To repeat the WebSocket control in a disposable source
copy, set `f=crates/ritsu-ws/src/frame/mask.rs`, then run
`python3 scripts/mutate.py "$f" "$f" 'chunks.iter().copied()' 'chunks.iter().rev().copied()'`
and the seed command above with the filter `fragmented_append_matches_one_mask`.
Require an equality failure, not a build error. The other controls are in
the linked scripts or the test itself.

## Independent Rust contracts

From the checkout root, run `bash scripts/bootstrap.sh --deductive TOOL`
for each tool below, then its command. Flux, Prusti, Aeneas and Creusot are
matrix jobs in scheduled and manually triggered full
[Checks](../.github/workflows/ci.yml), not prerequisites for `affected`.
Each has a ten-minute budget including setup. The cold Creusot Deep checks
[job](https://github.com/mkusaka/ritsu/actions/runs/52871471525) took 4:27
(219 s setup, 42 s proof and controls), so it moved to full Checks. Its
cache keys the plugin, OCaml switch, Why3, Why3find and proof data to the
installer pins and runner architecture. It does not cache proof results.
Compare cold and warm setup and proof steps on the full Checks runner.

| Tool | Prior hosted setup | Prior hosted proof and controls | Total |
| --- | ---: | ---: | ---: |
| Flux | 12 s | 11 s | 30 s |
| Prusti | 23 s | 96 s | 126 s |
| Aeneas | 18 s | failed at Coq startup | 26 s |
| Creusot | 219 s | 42 s | 267 s |

The first three rows are from [Checks run 52871467161](https://github.com/mkusaka/ritsu/actions/runs/52871467161),
before widening. The Aeneas failure was a missing Linux findlib config,
not a failed theorem. None of these is a timing of the widened jobs.

The [installer](../scripts/checkers/install.sh) checks release SHA-256s and
uses a separate rustup home per tool. Use Ubuntu 24.04 x86-64 with rustup,
Python 3.11+, Java and the normal bootstrap prerequisites, or an arm64 Mac
with Java and Rocq 9.3.0. Linux uses the unpacked Coq 8.18 packages.

These are **deductive proofs**, not bounded search or sampled tests. None
proves a whole crate. [Contracts](../scripts/checkers/contracts.py) selects
unique items from production source, including methods and functions inside
I/O emitters, then adds attributes only in a temporary crate. No workspace
dependencies, feature switches or changes to Verus input. Each row names
one control; rerun the same command to check every defect separately.
Compiler failure is not a negative proof. Trust the projection, the pinned
compilers, library specifications and backends. No proof of termination,
allocator success, kernel behavior or correct choice of call arguments.

* **Flux** — `python3 scripts/checkers/contracts.py flux`, nightly
  2026-11-23. Strict overflow checking, 21 functions checked, 148
  constraints solved, 21 defects rejected. All functions in the cursor,
  copy and window emitters, plus ring consumed prefix, tag and index;
  HTTP/1 body window, field colon and packed word; HPACK field charge;
  HTTP/2 size, fragment, take, magic, gather, advance and pending. Examples:
  four readable bytes imply a 32-bit packed word; the preface loop cannot
  overrun either slice and returns the remaining length; HPACK success
  includes the 32-byte overhead and stays within the list limit. The
  three-byte frame length requires at least three bytes. Returned `Some`
  bounds need not imply acceptance of every valid input. `gather` bounds
  the selected count, not the new vector length or contents. Verus proves
  the actual appended sequence under its library contracts. Without
  preconditions Flux also flagged two subtractions in the stream rules.
* **Prusti** — `python3 scripts/checkers/contracts.py prusti`, nightly
  2026-08-15. Viper checks eight items with overflow checking. For any
  connection and live stream it checks key matching, the decreasing cut,
  odd and increasing peer IDs, release replay accounting, credit charge,
  release and grant, and frame cursor advancement. Check the final borrowed
  fields on success and refusal, including padding credit. Assume total
  credit at most 2³¹−1, release within held credit, held within received,
  and cursor within length where specified. All eight controls failed,
  including crediting the full wire length instead of only the padding.
  Without the contracts the complete stream rules module produced five
  possible overflows; these were missing caller premises, not five bugs.
* **Creusot** — `python3 scripts/checkers/creusot.py`, 0.16.0 on nightly
  2026-10-26. [Two contracts](../scripts/checkers/creusot.py), translated
  to Coma and discharged with Why3 `05bf4ddf`, Why3find `89dd8721` and
  Z3 5.3.2. The HTTP/2 `Credit` structure has the same initial bound as
  in Prusti. Check acceptance, all three final fields and unchanged state
  on refusal. In the preface comparison loop a two-bound invariant proves
  consumption within both inputs and exact remaining length even on a
  mismatch. Crediting body bytes twice failed `vc_charge` (8/9); retaining
  the mismatching byte failed `vc_magic` (12/13). Verus additionally
  states the credit sum and proves byte equality before the mismatch.
  This does not cover HPACK eviction or the chunk decoder. On Mac use
  OCaml 5.5.2, Autoconf, pkg-config and GMP. The isolated headless switch
  avoids GUI dependencies; the GMP linker and OCaml stub paths are needed
  for the native and bytecode builds respectively. The release pins Why3
  and Why3find by Git object; opam still resolves their build dependencies.
* **Aeneas** — `bash scripts/checkers/aeneas.sh`, bundled Charon, nightly
  2026-11-25. Charon reads the entire production `rules.rs` as a module and
  starts at `finish`. Aeneas generates Coq from MIR each time. Only the
  notation import is qualified to distinguish library from inner module.
  [The theorem](../scripts/checkers/Finish.v) equates the result with both
  pointwise ORs for arbitrary old ends and events. Four cases on old ends,
  no assumptions reported by the kernel. Replacing remote OR with AND
  broke unification after the translation still compiled. Verus states the
  same equations and their closed-state consequence in five attribute lines;
  the independent statement and proof take five lines. The Verus stream root
  verified 143 items including callers. Coq checks a successful return, not
  just the flags conditional on success, but does not connect the event to
  a particular stream. Neither found a production discrepancy.

### Widened production checks

Flux adds 37 production functions, Prusti seven, and Aeneas/Rocq two:
46 distinct functions beyond the original contracts, with a planted defect
rejected for each. Creusot's original two contracts remain in the matrix.
The [complete module inventory](checker-modules.md) names each production
source path, the linked provers and the next cheap claims. Counts below are source paths with a link,
not functions or whole-module proofs; columns can overlap.

| Crate | Paths | Verus | Kani | Flux | Prusti | Aeneas | Creusot |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| ritsu-http-proto | 53 | 44 | 0 | 7 | 4 | 1 | 2 |
| ritsu-ws | 19 | 11 | 0 | 1 | 1 | 1 | 0 |
| ritsu-tls | 18 | 8 | 0 | 0 | 0 | 1 | 0 |
| ritsu | 222 | 118 | 0 | 9 | 0 | 0 | 0 |
| ritsu-core-proto | 60 | 24 | 1 | 0 | 0 | 0 | 0 |

| Group | Further production claims | Example rejected control |
| --- | --- | --- |
| HTTP/1 chunk and head limits | Flux checks all selected line scanning, decimal/hex arithmetic, chunk prefix and bounded body slicing together, including `plain::copy_plain`. Prusti checks the head and chunk transitions and agreement between length declarations. | Flux rejects inspecting one byte past the chunk prefix or passing an uncapped slice to `scan_line`; Prusti rejects an incorrect next CRLF state. |
| Packed headers and HPACK | Flux checks token and trim indexing, packing array access, continuation integer accumulation and a maximum of ten consumed HPACK integer bytes. Prusti checks one-based static and dynamic table indices and rejects indices outside their live table. | Flux rejects permitting an eleventh continuation byte; Prusti rejects an index exactly past the dynamic table end. |
| HTTP/2 windows | Flux checks two-window debit, including zero-length debit on negative credit, and overflow in signed adjustment. Prusti checks when pending credit is due. | Flux rejects debiting only the stream or resetting adjusted credit to zero; Prusti rejects skipping the exact half-window threshold. |
| WebSocket lengths and handoff | Flux checks header-width bounds and 63-bit, minimal-length and message-budget admission, including accumulated continuation length. Prusti checks deadline staleness; Aeneas/Rocq checks when the port has residue. | Reject forgetting previous fragments, missed deadline changes, and failing to re-notify for queued residue. |
| TLS handoff | Aeneas/Rocq proves the successful result pair of `handshake_exit` for all boolean inputs, with no axioms reported. | Reject issuing tickets after handshake failure. |
| Ring and timers | Flux checks ring depth, reserve/refund, fence/witness, scan countdown, tick anchor and offset through `MissedTick::advance`, timer stamp overflow, rate refill and charge. | Reject replacing an armed marker too early, returning a zero skip interval, or always choosing burst mode. |

Each new advertised function has a separate deliberately wrong body. The
positive run is required first; Rust compilation or translation failure does
not satisfy the negative check. Flux checks the helpers called by other
selected bodies without trust annotations. The vector-copy refinements
prove index and selected-count bounds, not the appended sequence or final
capacity; the Verus framing proof also checks the sequence. The packed
writer check does not prove a round trip. Aeneas did not translate boolean
`!=` to well-typed Coq in `stale`; Prusti checks the body instead. The packed diagnostic trace is
still open: Flux's library model did not expose the `u64` minimum used by
`metrics::micros`, so that body is not counted.

### Caller bounds and trust

These are cross-prover boundaries, not new assumptions inserted into
production. An existing caller proof (where noted) does not turn the
standalone harness into a proof of the runtime calling context.

| Contracts | Premise and where it comes from |
| --- | --- |
| HTTP/1 `head_line`, `scan_line`, `copy_plain` | Initial scratch length is at most the line limit (`scan`'s state invariant). Flux checks that this bound is passed from `head_line` through `scan_line` to `copy_plain`; the next call's buffer invariant remains on the production caller/Verus proof. |
| Packed `prefix`, `number` | Name/value sizes are at most entry size when packing, and reading a packed word requires `at + 4 <= input.len()`. The packed code and Verus client check the layout; these are explicit when checking the helpers alone. |
| HTTP/2 `size`, `gather`, `advance`, `pending` | `size` needs three bytes (the fixed frame header); `gather` starts at or below its end and cursor operations start at or below their slice length. Assume the caller maintains these bounds across reads; the existing Verus frame proof reasons about that state. |
| HTTP/2 `charge`, `release`, `grant`, `release_count`, `adjust` | Total credit at most 2³¹−1, release at most held, held at most received, and signed window initially in [−(2³¹−1), 2³¹−1]. These are stream invariants at the Verus callers; independent checks do not cover event or stream selection. |
| I/O `room`, `write_boundary`, `commit_write`, `window_start`, `exposed`, `exposed_mut` | Copy total does not exceed target; the cursor starts at or before end; initialized bytes cover a window's size; exposed slice length covers the requested suffix. These bounds remain on the copy/window callers. |
| WebSocket `admit` | The previous fragmented message size is at most the configured message cap. The Verus header reader maintains this across header reads; the independent check starts at scalar admission. |
| Ring `refund_slots` | Free slots plus returned charge fit `usize`. This assumes a charge is refunded at most once and belongs to the original budget (`uring/budget.rs`); it is not a Flux proof of lifecycle or kernel completion. |
| `advance_tick`, `refill` | Period is nonzero (`Interval::at` rejects zero; the simulated interval stores `NonZeroU64`). Tokens do not exceed capacity on entry to locked `refill` (`time/rate.rs`); construction and subsequent calls are outside the projection. |

All projections rely on the pinned compiler/translator and solver, library
specifications (including slice and vector operations), and 64-bit types.
They make no claim about allocation, scheduling, weak memory, rustls's
cryptography or the kernel.

## Coverage and maintenance inventory

Snapshot 2026-12-31. Links identify upstream release, tag, registry or source
revision; dates in parentheses are upstream push months, not guarantees of
support. For projects without a matching release use a source revision. Rust
versions here are compiler versions, not sanitizer runtime version numbers.
Local use is from [Cargo.lock](../Cargo.lock), [suites](../scripts/check.sh),
[deep jobs](../.github/workflows/deep-checks.yml) and [fuzz targets](../fuzz/fuzz_targets).
SC means sequential consistency. A **bounded** pass, in particular Loom or
Kani, is **not** a proof beyond the stated domain.

| Tool, version and maintenance | Evidence and memory semantics | Bounds or premises | Ritsu today; missing coverage or reason not to add |
| --- | --- | --- | --- |
| [Loom 0.7.3](https://github.com/tokio-rs/loom/tree/v0.7.3) (Nov) | Reduced bounded schedule search, incomplete C11 including weaker treatment of SC | Instrumented threads, steps, preemptions and modeled operations; misses some load reorderings | Runtime park, shared futures and prototype room, alarm, task. No arbitrary destructor or OS; keep small explicit races. |
| [Shuttle 0.9.12](https://github.com/awslabs/shuttle/tree/v0.9.12) (Dec) | Sampled schedules or finite DFS, SC | Seeds, steps, runnable threads, substituted synchronization | Both model builds, hostile and stalled workers. Not a weak-memory check; add the idle cut. |
| [Kani 0.69.0](https://github.com/model-checking/kani/releases/tag/kani-0.69.0) (Dec) | Bounded symbolic Rust/CBMC, machine-width arithmetic and pointer checks; sequential here | Harness inputs, loop unwinding, recursion and allocation; require unwinding checks | New weekly native cell; not arbitrary Rust aliasing or the scheduler. |
| [Miri](https://github.com/rust-lang/miri/tree/a97354f248) (Dec), rolling nightly | Interpreted executions; data races, provenance, partial weak memory, Stacked or Tree Borrows | Executed MIR, seeds and supported syscalls; borrow rules experimental | Both models on core, Tree elsewhere, strict provenance. Keep; no native kqueue or complete weak exploration. |
| [GenMC 0.20.0](https://github.com/MPI-SWS/genmc/tree/v0.20.0) (Oct) | Stateless exploration of supported LLVM executions, RC11 or selected model | Finite threads/loops, supported IR and primitives | Not installed in checks. Upstream lists LLVM 19–22, local compiler uses 23; revisit for `room::change` retries, not a C rewrite. |
| [herd7 7.59](https://github.com/herd/herdtools7/releases/tag/7.59) (Dec) | Enumerates allowed litmus outcomes under chosen CAT model, e.g. AArch64 | Fixed instructions, locations and events | No Rust source link. Use for a disputed lowering only. |
| [TLC 1.8.0](https://github.com/tlaplus/tlaplus/releases/tag/v1.8.0) / [Apalache 0.63.0](https://github.com/apalache-mc/apalache/releases/tag/v0.63.0) (Dec) | Explicit finite TLA+ safety/liveness or symbolic bounded transitions; atomic actions, no Rust memory model | Finite constants, fairness for progress; symbolic depth or separate inductive argument | Existing verus-tla is neither. Consider a cyclic starvation witness before a protocol rewrite, not a parallel production spec. |
| [P 3.1.0](https://www.nuget.org/packages/P/3.1.0) ([Dec](https://github.com/p-org/P)) | Systematic or sampled asynchronous machine traces; mailbox semantics | Actors, queues, nondeterminism and step cap | No current model; would duplicate driver events without checking Rust. |
| [Stateright 0.31.0](https://crates.io/crates/stateright/0.31.0) ([Dec](https://github.com/stateright/stateright)) | Exhaustive reachable finite states or simulation, model transitions | State identity, finite actors and message alphabet/queues | No current use. Prefer existing sequential histories until a global cycle matters. |
| [Creusot 0.16.0](https://github.com/creusot-rs/creusot/releases/tag/v0.16.0) (Dec) | Deductive all-input contracts via Why3 for supported Rust; sequential borrows | Invariants, termination where claimed, external specs | [Credit updates and HTTP/2 preface scan](#independent-rust-contracts); no native calls. |
| [Flux 449f299227](https://github.com/flux-rs/flux/tree/449f299227) (Dec) | Refinement proofs across typed inputs; no native weak memory | Supported types, refinements and trusted signatures | [Production length, index and timer bounds](#widened-production-checks); does not prove iterator order. |
| [Prusti v-2026-11-27-1309](https://github.com/prusti/prusti/tree/v-2026-11-27-1309) (Dec) | Deductive Viper contracts for supported sequential Rust | Loop invariants, external functions, overflow settings | [State, credit and table contracts](#widened-production-checks), not a lock model. |
| [Aeneas f06cd91e15](https://github.com/AeneasVerif/aeneas/tree/f06cd91e15) (Dec) | Translates supported safe Rust to functional definitions; universal only after backend proofs | Translation subset, external semantics and termination | [Half-close, WebSocket residue and TLS handshake theorems](#widened-production-checks); no unsafe cells or native atomics. |
| [Bolero 0.13.7](https://crates.io/crates/bolero/0.13.7) ([Nov](https://github.com/camshaft/bolero)) | Generated or coverage-guided samples; native execution | Backend, corpus, bytes and budget | No use; 18 libFuzzer targets already share properties. Avoid a second driver for the same oracle. |
| [proptest 1.12.0](https://crates.io/crates/proptest/1.12.0) + [state machine 0.9.0](https://crates.io/crates/proptest-state-machine/0.9.0) (Oct) | Sampled, shrunk values or sequential action traces, native | Cases, sizes, generator, reference relation | proptest already used; not the extension. Use existing `Spec` and fragmented mask property before adding it. |
| [cargo-mutants 27.1.0](https://github.com/sourcefrog/cargo-mutants/releases/tag/v27.1.0) (Dec) | Test sensitivity, not correctness; test binary memory model | Operators, files, timeout and tests | Five areas in sevenths plus separate callback swaps. No guarantee against omitted faults or equivalent edits. |
| [Sanitizers](https://doc.rust-lang.org/nightly/unstable-book/compiler-flags/sanitizer.html), [Rust nightly](https://github.com/rust-lang/rust/commit/543beefeb) 1.103.0 / LLVM 23.1.8 (Dec) | Native samples; TSan happens-before races, ASan invalid memory accesses | Instrumentation including std, platform, inputs, schedules | TSan on real channel/lock/oneshot threads, not stack-switching models. ASan useful at native boundaries, not proof of pinning. |
| [cargo-careful 0.4.10](https://github.com/RalfJung/cargo-careful/releases/tag/v0.4.10) (Oct) | Nightly native executions with extra checks including rebuilt std | Tests, enabled checks and targets | No use; overlaps Miri and sanitizer runs without systematic scheduling. |
| [Lincheck 4.0](https://github.com/JetBrains/lincheck/releases/tag/lincheck-4.0) (Dec), style only | Search for a sequential explanation of a finite concurrent history; generator determines memory behavior | Logged intervals, legal pending operations, spec and search limit | Rust [checker](checking.md), not JVM library; 2 million search steps then panic. No service guarantee for parked calls. |
| [Deterministic simulation](../crates/ritsu-check/src/sim.rs) 0.1.0 at `952b045c` (Dec) | Sampled replay, virtual clock, SC Shuttle workers | Seed, turns, injected faults and simulated world | Existing sockets, repeats, short reads and stalls; kernel semantics and real elapsed time absent. |
| [iRC11 d2b273e8](https://github.com/verus-lang/verus/tree/d2b273e8d5831a607c144597d57e885f8050d34a) (Nov snapshot) | Deductive weak-memory histories and thread views | Relations, order projection, identity and history premises | Existing release chains and new worker token. Not a proof that Rust or hardware generates these histories. |

## What remains worth checking

Use the [assumption ledger](proof-assumptions.md) for the exact declarations
and existing test names. Do not replace a premise with a successful sample.

| Boundary | Independent check and remaining limit |
| --- | --- |
| `assume_specification` for UTF-8, drain/extend, first entry, reserve/rotate, mutex and guard | Keep `verus-memory` tests `checked_utf8` and `std_specs` against real std: split scalars, partial drains, sparse minima, wrapped deque, poison and relock. Compare the retained BTreeMap binding after unused entry drop; this cannot check the verifier's `entry_kept` prophecy. |
| Opaque child arena, `Ready`/`Next`, request wrappers, `drop` | Sparse key reuse and JoinSet cancellation plus Miri, Loom/hostile wakers and destructor counters after unlocking. Distinguish requests from eventual polls. A contract that only consumes a value gives no receipt for a destructor. |
| Socket family, string construction and lowercase | Retain mixed-family attempts, redirect/pool key and non-ASCII prefix tests; no DNS or allocation guarantee. |
| `external_body` for `append_blocks`; codecs | New differential test above. Keep HPACK table eviction/Huffman budget comparisons, QPACK split `Instructions::feed` and round trips, HTTP/1 chunk/trailer limits and every split including pipelined suffixes, WebSocket frame/reference decoding. Use generated multi-call histories alongside independent length proofs. |
| `task/cell.rs`, pin and layout | Kani checks native slot storage. Miri on task histories with both borrow models, alignment tests and native drop counters remain needed; one payload representation cannot cover every future. |
| `marks`, `timers::write`, `room::change`, TLS loans | Combine small Loom cuts, scripted spurious CAS failure and seeded Shuttle stalls. Distinguish actual failed-CAS observations from the expected operand; keep the [weak wrapper limitation](proof-assumptions.md). Cancel a TLS loan while the read is pending. These direct gaps stay open. |
| Kernel operations: kqueue deletion, eventfd, ring arming | Compare injected stale, repeated, short and interrupted events with native descriptor reuse, saturated-counter and ring tests. Simulation tests the adapter, never the kernel. Keep platform jobs even if a model passes. |
