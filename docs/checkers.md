# Which checker should run next?

**Check the actual calls, including properties another tool already checks.**
Independent checks complement each other, so overlap excludes none of them. The
interrupted-read and fragmented-mask tests run in the `stable` suite and the
visibility proof in `weak-even`. [Checks](../.github/workflows/ci.yml) also
selects Kani, the [atomic access review](atomic-accesses.md) with its compiled
herd7 cuts, GenMC and two Loom targets by input hash, and runs all of them on a
full run. A full run also has the [deductive jobs](#independent-rust-contracts)
for Flux, Prusti, Aeneas and Creusot, which no push selects.
`check.sh affected` runs the selected Verus and Kani roots (including weak
memory when that verifier is installed); the other checkers remain CI jobs.
The adaptive lookout comparison is manual:
it builds two historical revisions and needs the full Git history.
[Weak memory](../.github/workflows/weak-memory.yml) stays manual for native Miri
samples.
Run [System models](system-models.md) separately.

**Pinned tools.** `scripts/bootstrap.sh` has one option for each installer in
`scripts/checkers`, and the installer holds the versions and SHA-256 sums. GenMC
builds only in Checks, from a pinned commit in [its action](../.github/actions/genmc/action.yml).
Checks caches Kani, herd7, GenMC and Creusot under the tool, the platform and the
hash of the file with the pins, so a changed pin never restores an older build. A
failed setup fails the job. Flux, Prusti and Aeneas install from scratch each time. The sums do not cover the package index from which opam resolves build
dependencies of herd7 and Creusot, the signed Ubuntu and LLVM packages, or what
rustup and Cargo check themselves.

At `952b045c` the [gap list](proof-gaps.txt) has 106 direct, 16 no-proof,
16 no-production, six model-only and three no-source entries. Those are
**relationships**, not counts of bugs or assumptions. The experiment below
ranks where each tool adds the most evidence; overlap is not a reason to
exclude one. Each harness needs a stated domain, a repeatable pass and a
planted defect rejected for the intended reason. Hosted setup and solver
time are measured separately; move a harness to the weekly job only if it
takes minutes on that runner.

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
4. **Independent checks**: TLC/Apalache and P now exercise the callback
   cut in 3. Stateright checks the separate stream-place regression on Rust.
   To cover 1, a model would also need the split scan. GenMC and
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
| [Shuttle](../crates/ritsu-check/tests/idle_probe.rs) `cargo +stable test --locked -p ritsu-check --test idle_probe -- --nocapture` | DFS, one reader, one close thread, 0–3 interruptions and at most two polls, a turn apart, of one pinned `append_some` with a waker that notes a wake. Two tests passed; the old single poll with `now` failed `missed data or EOF`. Uses the actual `now`, cooperative retry and default append, a copy of the loop in `Transport::probe`, not a TLS or OS model. |
| [Loom](../scripts/checkers/lookout.rs) `bash scripts/checkers/lookout.sh` | One writer advances the turn twice, two relaxed samples, work available, a sleeper assumed, initial slow cadence. `b2a223ef` kept the next tick fast after two retries. `5dd71570` passed (four two-retry executions, 0.01 s); deleting `!self.confirming` in a copy failed `retry renewed fast mode`. This checks `waiting_work`, `sampled` and `millis`, not clocks, worker service or performance. Requires those Git objects. |
| [proptest](../crates/ritsu-ws/src/frame/mask.rs) `PROPTEST_RNG_SEED=7103 cargo +stable test --locked -p ritsu-ws --lib frame::mask::tests` | Two tests passed (0.01 s). Default 256 generated cases: arbitrary four-byte key, `usize` offset, existing prefix, 1–8 pieces of 0–65 bytes. Compare the complete result to one Verus-checked `apply_mask`. Reversing complete blocks in the trusted iterator failed on the first case and shrank to 32 bytes, last byte 1, zero key and offset. Both paths share XOR and key rotation; not an independent proof of those. |
| [Kani](../scripts/checkers/task_cell.rs) `bash scripts/check.sh kani --harness replace_one_waker_slot` | Kani 0.69.0, CBMC 6.11.0, two native `Cell<Option<u32>>` slots, either index, arbitrary old values and replacement, one owner at a time, four replacements including two clears. No unbounded loop. 0/266 failed, six unreachable (0.82 s verifier output). `value.add(1)` instead of `value` in `Owned::with` failed `pointer outside object bounds`. Unsupported caller location and foreign call reported; no reachable unsupported operation passed as checked. |
| [iRC11](../crates/verus-memory/irc11/core_token.rs) `python3 scripts/run-proofs.py --fresh crates/verus-memory/irc11/core_token.rs` with `IRC11_VERUS` per [memory](memory.md) | 26 verified (5.19 s). One parked seat, any nonempty finite run of sets, one take. `--cfg weak_take` on the root failed exactly `q[last].end.contains(q[i].start)` (25 verified, one error). [Visibility suite](../scripts/memory.sh) checks that diagnostic. A rejected proof is not a concrete stale read. |

**Idle is an observation, not a guarantee.** The client polled once until
`be50f3ee` and took an interrupted read for an empty socket. The probe now
polls the same read at most twice, a turn apart. Pending without a wake means
that the read waits, so the connection may be reused, also after one
interruption. A second consecutive interruption leaves the state of the stream
unknown, and the connection is refused. Input can still arrive just after the
probe, so never infer safe replay of a request from its result.

**Scope of the proof.** The new root runs the production `token::set` and
`take` with one-operation adapters. Given adjacent successful RMWs in one
modification order, it checks the old and new words, only the first ring,
and visibility of every publisher's starting view after take. It retains
only AcqRel from the requested SeqCst swaps. The supplied history, location
identity, connection to `marks.rs` and actual bell delivery remain premises.
It does not authorize weakening the two-location sleep handshake.

**Effort and control reproduction.** The standalone cell harness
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
Each has a ten-minute budget including setup. Creusot runs on the eight-core
`LONG_RUNNER`, the others on `SHORT_RUNNER`. The Creusot
cache keys the plugin, OCaml switch, Why3, Why3find and proof data to the
installer pins and runner architecture. It does not cache proof results.

| Tool | Hosted setup | Proof and controls | Job |
| --- | ---: | ---: | ---: |
| Flux | 11 s | 86 s | 105 s |
| Prusti | 12 s | 110 s | 130 s |
| Aeneas | 15 s | 4 s | 26 s |
| Creusot, cold | 256 s | 40 s | 317 s |

From [Checks run 52912991575](https://github.com/mkusaka/ritsu/actions/runs/52912991575).
A run that restores Creusot from the cache has not been timed yet.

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
source path, the linked provers and the next cheap claims, with counts per crate.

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
| [Shuttle 0.9.12](https://github.com/awslabs/shuttle/tree/v0.9.12) (Dec) | Sampled schedules or finite DFS, SC | Seeds, steps, runnable threads, substituted synchronization | Both model builds, hostile and stalled workers. Not a weak-memory check. |
| [Kani 0.69.0](https://github.com/model-checking/kani/releases/tag/kani-0.69.0) (Dec) | Bounded symbolic Rust/CBMC, machine-width arithmetic and pointer checks; sequential here | Harness inputs, loop unwinding, recursion and allocation; require unwinding checks | Normal and affected Checks; see the [coverage map](#kani-coverage-and-limits). Not arbitrary Rust aliasing or the scheduler. |
| [Miri](https://github.com/rust-lang/miri/tree/a97354f248) (Dec), rolling nightly | Interpreted executions; data races, provenance, partial weak memory, Stacked or Tree Borrows | Executed MIR, seeds and supported syscalls; borrow rules experimental | Both models on core, Tree elsewhere, strict provenance. Keep; no native kqueue or complete weak exploration. |
| [GenMC 0.20.0](https://github.com/MPI-SWS/genmc/tree/v0.20.0) (Oct) | Stateless exploration of compiled Rust IR under RC11 and IMM | Two threads, one handoff, supported IR and primitives | [LLVM 23 fork and controls](#genmc-on-stable-rust-ir) in Checks; upstream CTest stays manual. No unbounded retry or service claim. |
| [herd7 7.58](https://github.com/herd/herdtools7/releases/tag/7.58) (pinned) | Enumerates allowed litmus outcomes under chosen CAT model, e.g. AArch64 | Fixed instructions, locations and events | [Release cuts](#compiled-memory-checks) on ARM64 and x86-64, including negative controls. |
| [TLC 1.7.4](https://github.com/tlaplus/tlaplus/releases/tag/v1.7.4) / [Apalache 0.63.0](https://github.com/apalache-mc/apalache/releases/tag/v0.63.0) (Dec) | Explicit finite TLA+ safety/liveness or symbolic bounded transitions; atomic actions, no Rust memory model | Finite constants, fairness for progress; symbolic depth or separate inductive argument | [Five finite systems](system-models.md), fair cycles in TLC and separate safety in Apalache, inductive for two of them. Rust tests replay selected TLC paths. |
| [P 3.1.0](https://www.nuget.org/packages/P/3.1.0) ([Dec](https://github.com/p-org/P)) | Systematic or sampled asynchronous machine traces; mailbox semantics | Actors, queues, nondeterminism and step cap | [Scope observer](../scripts/models/Delivery.p) versus successor return, corresponding to two orders in the handoff replay. |
| [Stateright 0.31.0](https://crates.io/crates/stateright/0.31.0) ([Dec](https://github.com/stateright/stateright)) | Exhaustive reachable finite states or simulation, model transitions | State identity, finite actors and message alphabet/queues | [Stream place](../scripts/models/stream/src/main.rs): execute the actual buffer and competing receive at the send cut. |
| [Creusot 0.16.0](https://github.com/creusot-rs/creusot/releases/tag/v0.16.0) (Dec) | Deductive all-input contracts via Why3 for supported Rust; sequential borrows | Invariants, termination where claimed, external specs | [Credit updates and HTTP/2 preface scan](#independent-rust-contracts); no native calls. |
| [Flux 449f299227](https://github.com/flux-rs/flux/tree/449f299227) (Dec) | Refinement proofs across typed inputs; no native weak memory | Supported types, refinements and trusted signatures | [Production length, index and timer bounds](#widened-production-checks); does not prove iterator order. |
| [Prusti v-2026-11-27-1309](https://github.com/prusti/prusti/tree/v-2026-11-27-1309) (Dec) | Deductive Viper contracts for supported sequential Rust | Loop invariants, external functions, overflow settings | [State, credit and table contracts](#widened-production-checks), not a lock model. |
| [Aeneas f06cd91e15](https://github.com/AeneasVerif/aeneas/tree/f06cd91e15) (Dec) | Translates supported safe Rust to functional definitions; universal only after backend proofs | Translation subset, external semantics and termination | [Half-close, WebSocket residue and TLS handshake theorems](#widened-production-checks); no unsafe cells or native atomics. |
| [Bolero 0.13.7](https://crates.io/crates/bolero/0.13.7) ([Nov](https://github.com/camshaft/bolero)) | Generated or coverage-guided samples; native execution | Backend, corpus, bytes and budget | Not tried on Ritsu here. The 18 existing libFuzzer targets identify properties an independent driver could check. |
| [proptest 1.12.0](https://crates.io/crates/proptest/1.12.0) + [state machine 0.9.0](https://crates.io/crates/proptest-state-machine/0.9.0) (Oct) | Sampled, shrunk values or sequential action traces, native | Cases, sizes, generator, reference relation | proptest already used; not the extension. Use existing `Spec` and fragmented mask property before adding it. |
| [cargo-mutants 27.1.0](https://github.com/sourcefrog/cargo-mutants/releases/tag/v27.1.0) (Dec) | Test sensitivity, not correctness; test binary memory model | Operators, files, timeout and tests | Five areas with rotating parts, four slices within HTTP, and separate feature-aware callback swaps. No guarantee against omitted faults or equivalent edits. |
| [Sanitizers](https://doc.rust-lang.org/nightly/unstable-book/compiler-flags/sanitizer.html), [Rust nightly](https://github.com/rust-lang/rust/commit/543beefeb) 1.103.0 / LLVM 23.1.8 (Dec) | Native samples; TSan happens-before races, ASan invalid memory accesses | Instrumentation including std, platform, inputs, schedules | TSan on real channel/lock/oneshot threads, not stack-switching models. ASan useful at native boundaries, not proof of pinning. |
| [cargo-careful 0.4.10](https://github.com/RalfJung/cargo-careful/releases/tag/v0.4.10) (Oct) | Nightly native executions with extra checks including rebuilt std | Tests, enabled checks and targets | Not tried on Ritsu here. A passing sample would be additional evidence, not schedule exploration. |
| [Lincheck 4.0](https://github.com/JetBrains/lincheck/releases/tag/lincheck-4.0) (Dec), style only | Search for a sequential explanation of a finite concurrent history; generator determines memory behavior | Logged intervals, legal pending operations, spec and search limit | Rust [checker](checking.md), not JVM library; 2 million search steps then panic. No service guarantee for parked calls. |
| [Deterministic simulation](../crates/ritsu-check/src/sim.rs) 0.1.0 at `952b045c` (Dec) | Sampled replay, virtual clock, SC Shuttle workers | Seed, turns, injected faults and simulated world | Existing sockets, repeats, short reads and stalls; kernel semantics and real elapsed time absent. |
| [iRC11 d2b273e8](https://github.com/verus-lang/verus/tree/d2b273e8d5831a607c144597d57e885f8050d34a) (Nov snapshot) | Deductive weak-memory histories and thread views | Relations, order projection, identity and history premises | Existing release chains and new worker token. Not a proof that Rust or hardware generates these histories. |

[Helium](https://github.com/viperproject/helium) is an e-graph backend for Viper, so it could become a second backend for the
output of Prusti. It does not check Rust itself. We read its README and corpus on 2027-01-01 and did not run it. It is not
adopted now: only our few Prusti contracts could use it, it does not check termination, and its list of known limitations is long.
Its corpus for panic freedom records gaps for range arithmetic, as of August 2026 and before Z3 was on by default. Look again when
Prusti can select it or it has a release.

## Kani coverage and limits

Provision with `bash scripts/bootstrap.sh --kani` on Linux x86-64 or macOS
arm64. The checksum-pinned release archive and the date-pinned Rust beta
(which rustup verifies) live in `.tools/kani`. The hosted job caches the
archive and dedicated toolchain, verifies the archive again on a cache hit,
and reports setup wall time and cache hit in its summary. This measures CI
provisioning, not runtime performance. Run `bash scripts/check.sh kani`
(all positives and controls) or append `--harness NAME` for one. The mutation
runner requires the named property to fail, not just a failed compilation or
an unwind limit. Worktree edits are never used as scratch space.
The controls of `std_boundaries` and `many_refunds` change the harness, not
production code. Except for `task_cell` and `runtime_words`, the roots are
compiled with `opt-level=1`, with overflow checks and debug assertions on. An
invalid operation that the optimizer removes can go unseen there.

### Unsafe inventory

The lexical [source gate](unsafe-sites.txt) finds thirteen unsafe operations or
impls (the other lines are lint declarations). List each here; logical
ownership, pinning and scheduling are not consequences of a CBMC pass.

| Site | Check or reason it is not a Kani claim |
| --- | --- |
| `ritsu-core-proto/src/runtime/queue/access.rs` `Sync for Access<T>` | [Exclusive visits](core-park-proof.md#queue-ownership): weak view transfer, concrete fence control and Loom. Key uniqueness and fairness are not Kani claims. |
| `ritsu-core-proto/src/runtime/queue/access.rs` `Deref` and `DerefMut` | Two cell pointer reborrows. Both Miri borrow models reject the earlier by-value reference guard and accept immediate reentry with the pointer. |
| `ritsu-core-proto/src/task/poll_waker.rs` `ptr::read` | [Poll borrow](tokio-burst-gap.md#poll-reference): Verus checks counts, Miri checks unwind and last owner, Loom checks an escaping clone. No provenance theorem. |
| `ritsu-core-proto/src/room.rs` `Waker::from_raw` | Test-only thread-local probe of reentry on clone and drop, including a refund during registration. |
| `ritsu-core-proto/src/task/cell.rs` `Owned::with` | `replace_one_waker_slot`: arbitrary values in two real native cells, sequential exclusive access; shifted-pointer control. Does not establish the right to obtain the cell. |
| `ritsu-core-proto/src/task/cell.rs` `Sync for Cell<T>` | Cross-thread uniqueness and visibility are premises of the sequential check; use the task rights proof, Loom and Miri. It is not possible to check weak-memory thread interleavings by checking one sequential `Sync` instance. |
| `ritsu-core-proto/src/task.rs` `Pin::new_unchecked` | The [task projection harness](../crates/ritsu-core-proto/src/task/kani_pin.rs) checks the real projection and destruction on one unmoved native slot, with two polls under one execution right. Arc lifetime, handoffs, arbitrary future layout and unwinding are outside this cut. |
| `ritsu/src/io/kqueue.rs` `kevent` | Kernel call; native macOS I/O suite. A local symbolic kevent stub would not exercise the call. |
| `ritsu-core-proto/src/sys/kqueue.rs` `kevent` | Separate kernel call; native macOS readiness suite. |
| `ritsu/src/uring/owner.rs` submission `push` | Kernel-shared ring storage and lifetime; strict Linux io_uring tests. |
| `ritsu/src/uring/owner.rs` marker `sq.push` | Same shared ring, distinct teardown call; strict Linux ring shutdown tests. |
| `ritsu/src/channel/rendezvous.rs` `Waker::from_raw` | Test-only drop callback using thread-local storage. The native test is about reentering a synchronized Rust operation from the retiring waker; a no-op waker or TLS stub would erase that behavior. |

Unsafe test and measurement fixtures outside `src` are not additional runtime
implementations: allocator forwarding in `ritsu-core-proto/tests/{readiness,task_cost}.rs`,
`ritsu-http/tests/{h2_memory,idle_memory}.rs` and `perf/{connmem/src/count,h1cost}.rs`
uses the real system allocator; `perf/h1cost.rs` and `perf/src/bin/timer_waits.rs`
use native clock or kqueue calls; `ritsu/tests/cases/io_path.rs` uses real kernel
ring and pinned buffers; `ritsu-core-proto/tests/sockets.rs` is a deliberately
invalid-descriptor process fixture, and `task_history.rs` checks an address in
Miri. `room_loom.rs` and `task_loom.rs` use Loom's raw wakers and instrumented
thread/cell operations, not another production implementation.

### Boundaries and expected evidence

| Roots | Concrete scope |
| --- | --- |
| [HTTP](../crates/ritsu-http-proto/src/kani_http.rs) and [HPACK](../crates/ritsu-http-proto/src/h2/hpack/kani_hpack.rs), [HTTP/2](../crates/ritsu-http-proto/src/h2/kani_frame.rs) | Symbolic octets and cut positions. HTTP/1 checks the production byte step at arbitrary start-line and chunk-size prefixes, the shared version boundary and response status grammar, an outgoing GET and interim response, and chunk length arithmetic. The complete request grammar timed out even with fixed GET targets. Native tests still exercise that grammar, bulk scanning and the header and trailer collectors. HPACK Huffman covers one codeword including EOS and hostile short bit strings; its public field block is complete, not incremental. QPACK instruction cuts compare the continuation or failure state. HTTP/3 checks the frame length gate separately from the complete-frame round trip. Its frame and QUIC integer cuts keep the original prefix per their stateless API. |
| [WebSocket](../crates/ritsu-ws/src/frame/kani_frame.rs) | Both extended length widths with arbitrary length octets, both mask roles, one short binary frame, and all cuts of an eight-byte mask. A separate two-block check covers block order and the existing prefix in the `append_blocks` external body. |
| [Words and layout](../scripts/checkers/runtime_words.rs) | Packed ticket lanes, vacancy identity and retry, sealing at the last revision, room balance and permit credit, arena ownership and reuse. A checked refund contract and an arbitrary-step induction check cover representable sequential counts. The annotated loop itself timed out in Kani even with a four-step unwind limit and explicit modifies set; the check verifies the base, exit and preservation conditions without claiming a loop-contract result. No wheel implementation is present in this revision (`git ls-files '*wheel*'`); current timer stamps are covered, not time, registration races or the kernel alarm. |
| [Standard-library adapters](../scripts/checkers/std_boundaries.rs) | UTF-8 result and errors, reserve/drain/extend/rotate, minimum entry and retention, guard access, socket address family and ASCII folding. Observe Rust outcomes, not Verus ghost prophecy, allocator failures or contention. Native guard and child-ready checks run only on Linux: macOS Kani reports unsupported `pthread_mutexattr_init` even on the uncontended path. |

## Compiled memory checks

Run `python3 scripts/checkers/atomics.py` for the source inventory; `check.sh
affected` includes it, because it needs no tool. For the
bounded checks use `bash scripts/bootstrap.sh --herd` then
`python3 scripts/checkers/herd.py`. Use an arm64 Mac or x86-64 Linux with
OCaml, make, pkg-config, GMP headers, Python 3.11+ and stable Rust with both
`aarch64-unknown-linux-gnu` and `x86_64-unknown-linux-gnu` standard libraries.
The optional installer verifies opam and herdtools archives, uses a private
switch with checksum-required dependencies and builds only the simulator.
No device or cross-linker is required.

[The extractor](../scripts/checkers/herd.py) compiles **slices**, not a
reimplementation of the runtime. It takes Rust atomic calls and fences
from the working tree, binds two locations, concrete operands and branch
choices, and compiles straight-line thread bodies with `rustc +stable -O`.
It reads the emitted instructions, following merged function aliases. ARM
uses LSE, not the LL/SC fallback. x86 uses AT&T syntax with herd's CMPXCHG
operand order. Its simulator rejects LOCK OR. Use the same-width LOCK XOR
only for OR zero on distinct private stack words and OR one on initially zero
single-writer discovery words. Values and locked events agree on these cuts;
flags are dead. This is not a general rewrite. Observe raw load registers
before boolean conversion. Byte/halfword zero-extension is immaterial for
these initially zero registers. No mixed-size accesses to a location.
The harness supplies the pairing, not the Rust compiler: no claim about
caller composition, aliasing, whole-program optimization or ISA conformance.

* **Both miss**: one registration vs one pending return (first or second
  vacancy queue), idle vs work discovery, earlier timer vs event role claim,
  watchdog rest vs attendance. Start at zero; publish one. Both reads zero
  would lose the notification. No concurrent removal, competing claim,
  duplicate bit or second deadline. The alarm abstracts time to old/new.
* **Stale payload**: one publisher and one reader. For plain sleep and the
  core seat, a notifier replacing PARKED must see the chosen bed. For stop,
  worker failure, driver close, term end, file sharing, test clock wake,
  owner look, busy count and home selection, the payload is a relaxed witness
  preceding publication. No wrap, second publication, callback or OS action.
* **Conditional visibility**: timed wait, root probe, channel occupancy and
  backoff, driver occupancy, slot, queue estimates, turn, sharing and
  promotion. Test the actual relaxed accesses with a separate release/acquire
  flag standing for a completed handoff. Without that premise a stale hint
  is legal. The cut neither assumes that every probe has such a handoff nor
  proves that a caller rechecks under lock. Loom covers several rechecks.

For each pair, recompile with fences removed and orderings relaxed (for
conditional visibility this removes the **assumed** handoff). Require the
bad outcome `Never` on both real cuts and `Sometimes` on weakened ARM.
TSO can still forbid a relaxed Rust outcome; do not require an impossible
x86 witness. Missing observations, compilation or model errors fail the run.
These are finite CAT checks, not Rust proofs or liveness results.

[Publication](../crates/ritsu-core-proto/tests/publication_loom.rs) races
one real phase change, term end or readiness edge against an observer. The
Loom control writes the payload too late. Native Miri swaps in standard
synchronization and omits that write for deterministic rejection. The
[one-shot](../crates/ritsu/loom/tests/native_sync.rs) uses the production
slot, observer and mutex critical sections under Loom, not a fabricated
atomic flag. One send and one poll must give a value or a detached wake;
the control drops the wake. Neither checks delivery by the OS. See the
manual workflow for exact filters, four seeds and both Miri borrow models. The
counter and completion samples run once per model. Miri is sampled evidence,
not exhaustive weak-memory exploration.

## GenMC on stable Rust IR

**Bounded evidence alongside other tools, never alone.** One registered
test (`spin-fmutex`) counts differently with newer Clang IR; details below.
The [driver](../scripts/checkers/genmc.py)
compiles the [harness](../scripts/checkers/genmc.rs) with stable Rust 1.101.0,
`-O -Cpanic=abort --emit=llvm-ir`. It runs the actual operations, then changes
one ordering or increment in a temporary source tree and recompiles. For each model it
requires a completed search with at least one complete execution, then exit
42 with the specified failure. A compile error or an interpreter crash is not
a rejected control. The counts below are complete executions per memory model
on LLVM 23.1.8, not counts of all possible thread schedules.

| Name | RC11 / IMM | Cut and observation | Relaxed control |
| --- | --- | --- | --- |
| `park` | 3 / 3 | One armed worker, one publisher. `Queued`, `sleep::tell`, set, bed, park CAS, optional ring lookup and take. A park that lost the CAS must see the notification; a ring selects the right bed and a notified take sees the publisher's byte. A timeout can precede the set. | `token::take` swap: `stale token` |
| `reserve` | 7 / 7 | One queue owner and one peer. Each successful visitor must still see its own relaxed marker before release. No retry or pointer access in this cut. | Omit owner SC fence: `duplicate front` |
| `seat` | 2 / 2 | One empty `room::Part`, one `give_back_at` through `cache_credit` and one `Part::take`. Success consumes the unit, preserves the high return count and sees the returner's byte. This tests a visibility edge, not a claim that admission requires that byte. | Return CAS: `stale seat` |
| `oneshot` | 4 / 4 | One `complete(7)` and one `poll_once` on the shared slot with a unit observer. A poll sees empty or 7. The publication edge belongs to the mutex, **not** a separate atomic slot. | Linux std mutex unlock swap: non-atomic race |

`sites` adds [13 cuts](../scripts/checkers/genmc_sites.py) for previously
unmapped [accesses](atomic-accesses.md). The same selector as herd7 reads
each operation from Rust. Each case had two complete executions on both
RC11 and IMM, and both rejected the control. Two threads, no wrap or retry:

* `depart`, `claim`, `closed`, `idle`: a worker stops attending, a worker
  claims a published bit, a driver closes, or the last busy turn leaves.
  Observing the change must carry a prior byte; relax the observing load
  or RMW to expose a stale byte. Not a claim that the caller needs that byte.
* `cursor`: two visitors to the same zero cursor cannot both get ticket
  zero. The ordering is already relaxed. Suppress the increment to expose
  the duplicate. No fairness or distribution claim.
* `queued`, `pinned`, `report`, `turns`, `count`, `publisher`, `ready`,
  `promotion`: one sample after a **separate assumed handoff**, no overwrite.
  Relax the harness release, not a production store already relaxed. A
  concurrent unguarded sample can be stale and fields need not agree.
  These checks do not prove the existence of that handoff in callers.

`sites` also checks the 172 test-only accesses as 20 **instrumentation**
cuts, not additional runtime protocols. The inventory scanner groups source
operations by method, ordering and reviewed atomic type. One update changes
zero to one (or the reverse for subtraction and flag swaps). For a load,
the harness supplies a relaxed store; for an update, a relaxed load. The
reader must see the new value after an assumed release/acquire handoff.
The control relaxes the handoff store. No overlap with a second update,
no claim about callback execution, polling, or RMW return values.

One spawned thread and the main thread use GenMC's 64-bit create/join ABI.
Storage is static; no allocator, unwinding or Rust thread runtime. Unexpected
external declarations fail the check. The seat has no competing taker, spare
unit, wrap or refill. Do not infer anything about spurious retries: GenMC
can strengthen a weak CAS annotated as a spin loop.
The park cut starts **after** arming; queue locking, a concurrent last look,
actual ringing and OS delivery are outside it. The one-shot runs the Linux
`rust-src` futex mutex's `try_lock` (the same CAS as fast `lock`) and `unlock`,
even on a non-Linux host. A failed attempt stops that side; a kernel call is
an error. No poisoning, contention loop, callback or destructor. These are
LLVM executions, not an aliasing check or a hardware mapping. In particular
GenMC labels exchange dependency tracking experimental under IMM.

Compare [the token proof](../crates/verus-memory/irc11/core_token.rs):
iRC11 also loses visibility on a relaxed take, but assumes an adjacent history
and covers any finite coalesced sequence. The [Loom call test](../crates/ritsu-core-proto/tests/call_loom.rs)
adds an independent notice and counts rings. [Room Loom](../crates/ritsu-core-proto/tests/room_loom.rs)
checks a moving unit across two parts; [one-shot Loom](../crates/ritsu-check/tests/oneshot.rs)
checks histories with the substituted mutex. Neither is an oracle for these
relaxed controls. No matching iRC11 proof of the concrete seat CAS or std
mutex is claimed. [Miri-GenMC](https://github.com/rust-lang/miri/blob/a97354f248/doc/genmc.md)
checks MIR using the library without the LLVM interpreter; it cannot validate
these IR transformations.

### Reproduce the GenMC checks

Use the external `llvm23` fork at `4cc698df8b2cf497049a5772588f03d663159fcd`
(based on `fab5bba7d9efaf76990227c2f59d62c11c7ea2a3`). No GenMC code is
linked into Ritsu. With the fork checked out in `$src`, a C++23 compiler,
LLVM and Clang 23, libffi, libedit, zlib, CMake, bc and `rust-src` installed:

```sh
cmake -S "$src" -B "$src/RelWithDebInfo" -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_PREFIX_PATH="$(llvm-config-23 --prefix)" -DBUILD_TESTS=ON
cmake --build "$src/RelWithDebInfo" -j2
export GENMC="$src/RelWithDebInfo/bin/genmc"
for model in park seat oneshot reserve sites; do python3 scripts/checkers/genmc.py "$model" || exit 1; done
ctest --test-dir "$src/RelWithDebInfo" --output-on-failure
```

The `.ll` input bypasses GenMC's experimental Cargo builder. Checks uses the
fork at `mkusaka/genmc`. The [manual upstream workflow](../.github/workflows/genmc.yml)
rebuilds on both LLVM 22 and 23 without the executable cache and runs all
registered tests. **Not a green upstream
suite:** the release registers `run-parallel` but does not ship
`scripts/run-parallel.sh`. Also, `MODELS=rc11 scripts/fast-driver.sh` in the
fork found no safety violation for `spin-fmutex` but counted 6,189 complete
and 31,200 blocked executions instead of 1,719 and 8,484. The same checker
matched the old counts on Clang 17 IR, not Clang 23 IR. This isolates an
input difference, not its cause or the validity of the extra paths. Restore the missing
driver and compare that case's transformed IR and spin-loop annotations with
LLVM 22 before trusting the port. Do not drop the test or change the expected
counts to fit. No hosted timing yet.

## Compiled memory in Checks

`atomic-cuts`, `genmc` and `weak-loom` are separate jobs on `SHORT_RUNNER`.
The first two follow the runtime sources and atomic inventory; GenMC also
follows the sources of its included library operations. Loom follows the
Cargo inputs for both test targets and their included sources. The full
run ignores recorded passes but can still restore tools. A cache miss
builds the tool, and a setup or check failure fails the job.

The herd7 cache holds just the simulator and its CAT models. The key includes
the runner architecture and the installer hash, which covers the herdtools7
7.58 source checksum. The GenMC executable key includes the fork commit,
architecture, installed LLVM version and build recipe. LLVM packages are
still installed to match the executable. The jobs log builds and checks
separately. Miri and upstream CTest are not part of these jobs.

One shared arm64 Mac run on stable Rust 1.101.0 (seconds, excluding lock wait):

| Check | Command wall time | Setup or build |
| --- | ---: | --- |
| Atomic inventory | 1.72 | No build |
| herd7, both architectures | 2.55 | Includes optimized Rust slice compilation; restored only the executable and CAT files |
| GenMC `park`, `seat`, `oneshot`, `sites` | 0.55, 0.56, 0.58, 9.97 | Includes per-cut Rust IR compilation; GenMC and LLVM were already installed |
| Loom `native_sync` | 11.02 | Cargo build 10.88; tests 0.05 |
| Loom `publication_loom` | 18.20 | Cargo build 18.14; tests 0.01 |

The resumed cold herd7 bootstrap (after the initial archive downloads) took
797 s. The local samples are not runner benchmarks.

Hosted jobs, from [a cold run](https://github.com/mkusaka/ritsu/actions/runs/52880995450)
and [a run with the tool caches](https://github.com/mkusaka/ritsu/actions/runs/52912991575):

| Suite | Cold job | Cached job | Checks alone | Job limit |
| --- | ---: | ---: | ---: | ---: |
| `atomic-cuts` | 181 s | 20 s | 5 to 7 s | 10 min |
| `genmc` | 243 s | 38 s | 9 to 10 s | 15 min |
| `weak-loom` | 38 s | 50 s | 28 to 40 s | 10 min |
| `kani` | 439 s | 445 s | 416 to 427 s | 30 min |

An earlier Kani job took 628 s on the same runner type. The step limits stay at five
minutes for the two compiled cuts and eight for Loom.

## What remains worth checking

Use the [assumption ledger](proof-assumptions.md) for the exact declarations
and existing test names. Do not replace a premise with a successful sample.

| Boundary | Independent check and remaining limit |
| --- | --- |
| `assume_specification` for UTF-8, drain/extend, first entry, reserve/rotate, mutex and guard | Keep `verus-memory` tests `checked_utf8` and `std_specs` against real std: split scalars, partial drains, sparse minima, wrapped deque, poison and relock. Compare the retained BTreeMap binding after unused entry drop; this cannot check the verifier's `entry_kept` prophecy. |
| Opaque child arena, `Ready`/`Next`, request wrappers, `drop` | Sparse key reuse and JoinSet cancellation plus Miri, Loom/hostile wakers and destructor counters after unlocking. Distinguish requests from eventual polls. A contract that only consumes a value gives no receipt for a destructor. |
| Socket family, string construction and lowercase | Retain mixed-family attempts, redirect/pool key and non-ASCII prefix tests; no DNS or allocation guarantee. |
| `external_body` for `append_blocks`; codecs | New differential test above. Keep HPACK table eviction/Huffman budget comparisons, QPACK split `Instructions::feed` and round trips, HTTP/1 chunk/trailer limits and every split including pipelined suffixes, WebSocket frame/reference decoding. Check the integer helpers independently as well as generated multi-call histories. |
| `task/cell.rs`, pin and layout | Kani checks native slot storage. Miri on task histories with both borrow models, alignment tests and native drop counters remain needed; one payload representation cannot cover every future. |
| `marks`, `timers::write`, `room::change`, TLS loans | Combine small Loom cuts, scripted spurious CAS failure and seeded Shuttle stalls. Distinguish actual failed-CAS observations from the expected operand; keep the [weak wrapper limitation](proof-assumptions.md). Cancel a TLS loan while the read is pending. These direct gaps stay open. |
| Kernel operations: kqueue deletion, eventfd, ring arming | Compare injected stale, repeated, short and interrupted events with native descriptor reuse, saturated-counter and ring tests. Simulation tests the adapter, never the kernel. Keep platform jobs even if a model passes. |
