# Which checker should run next?

**Check the actual calls, including properties another tool already checks.**
The owner's 2026-12-31 decision makes independent checks complementary, not
alternatives. The interrupted-read and fragmented-mask tests remain in
`stable`, the visibility proof in `weak-even`, and Kani runs in normal
[Checks](../.github/workflows/ci.yml) and in `check.sh affected`. The adaptive
lookout comparison is manual: it builds two historical revisions and needs
the full Git history.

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
| [Shuttle](../crates/ritsu-check/tests/idle_probe.rs) `cargo +stable test --locked -p ritsu-check --test idle_probe -- --nocapture` | DFS, one reader, one close thread, 0–3 interruptions and at most two polls of one pinned `append_some` with a waker that notes a wake. Two tests passed; the old single poll with `now` failed `missed data or EOF`. Uses the actual `now`, cooperative retry and default append, a copy of the loop in `Transport::probe`, not a TLS or OS model. |
| [Loom](../scripts/checkers/lookout.rs) `bash scripts/checkers/lookout.sh` | One writer advances the turn twice, two relaxed samples, work available, a sleeper assumed, initial slow cadence. `b2a223ef` kept the next tick fast after two retries. `5dd71570` passed (four two-retry executions, 0.01 s); deleting `!self.confirming` in a copy failed `retry renewed fast mode`. This checks `waiting_work`, `sampled` and `millis`, not clocks, worker service or performance. Requires those Git objects. |
| [proptest](../crates/ritsu-ws/src/frame/mask.rs) `PROPTEST_RNG_SEED=7103 cargo +stable test --locked -p ritsu-ws --lib frame::mask::tests` | Two tests passed (0.01 s). Default 256 generated cases: arbitrary four-byte key, `usize` offset, existing prefix, 1–8 pieces of 0–65 bytes. Compare the complete result to one Verus-checked `apply_mask`. Reversing complete blocks in the trusted iterator failed on the first case and shrank to 32 bytes, last byte 1, zero key and offset. Both paths share XOR and key rotation; not an independent proof of those. |
| [Kani](../scripts/checkers/task_cell.rs) `bash scripts/check.sh kani --harness replace_one_waker_slot` | Kani 0.69.0, CBMC 6.11.0, two native `Cell<Option<u32>>` slots, either index, arbitrary old values and replacement, one owner at a time, four replacements including two clears. No unbounded loop. 0/266 failed, six unreachable (0.82 s verifier output). `value.add(1)` instead of `value` in `Owned::with` failed `pointer outside object bounds`. Unsupported caller location and foreign call reported; no reachable unsupported operation passed as checked. |
| [iRC11](../crates/verus-memory/irc11/core_token.rs) `python3 scripts/run-proofs.py --fresh crates/verus-memory/irc11/core_token.rs` with `IRC11_VERUS` per [memory](memory.md) | 26 verified (5.19 s). One parked seat, any nonempty finite run of sets, one take. `--cfg weak_take` on the root failed exactly `q[last].end.contains(q[i].start)` (25 verified, one error). [Visibility suite](../scripts/memory.sh) checks that diagnostic. A rejected proof is not a concrete stale read. |

**Idle is an observation, not a guarantee.** The client polled once until
`be50f3ee` and took an interrupted read for an empty socket. The probe now
polls the same read at most twice. Pending without a wake means that the read
waits, so the connection may be reused, also after one interruption. A second
consecutive interruption is the error `Interrupted`, and the connection is
refused. Input can still arrive just after the probe, so never infer safe
replay of a request from its result.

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
| [GenMC 0.20.0](https://github.com/MPI-SWS/genmc/tree/v0.20.0) (Oct) | Stateless exploration of supported LLVM executions, RC11 or selected model | Finite threads/loops, supported IR and primitives | Not installed in checks. Upstream lists LLVM 19–22, local compiler uses 23; revisit for `room::change` retries, not a C rewrite. |
| [herd7 7.59](https://github.com/herd/herdtools7/releases/tag/7.59) (Dec) | Enumerates allowed litmus outcomes under chosen CAT model, e.g. AArch64 | Fixed instructions, locations and events | No Rust source link. Use for a disputed lowering only. |
| [TLC 1.8.0](https://github.com/tlaplus/tlaplus/releases/tag/v1.8.0) / [Apalache 0.63.0](https://github.com/apalache-mc/apalache/releases/tag/v0.63.0) (Dec) | Explicit finite TLA+ safety/liveness or symbolic bounded transitions; atomic actions, no Rust memory model | Finite constants, fairness for progress; symbolic depth or separate inductive argument | Existing verus-tla is neither. Consider a cyclic starvation witness before a protocol rewrite, not a parallel production spec. |
| [P 3.1.0](https://www.nuget.org/packages/P/3.1.0) ([Dec](https://github.com/p-org/P)) | Systematic or sampled asynchronous machine traces; mailbox semantics | Actors, queues, nondeterminism and step cap | No current model; would duplicate driver events without checking Rust. |
| [Stateright 0.31.0](https://crates.io/crates/stateright/0.31.0) ([Dec](https://github.com/stateright/stateright)) | Exhaustive reachable finite states or simulation, model transitions | State identity, finite actors and message alphabet/queues | No current use. Prefer existing sequential histories until a global cycle matters. |
| [Creusot 0.16.0](https://github.com/creusot-rs/creusot/releases/tag/v0.16.0) (Dec) | Deductive all-input contracts via Why3 for supported Rust; sequential borrows | Invariants, termination where claimed, external specs | Not tried on Ritsu here. A second arithmetic proof would cover arithmetic, not native calls. |
| [Flux 449f299227](https://github.com/flux-rs/flux/tree/449f299227) (Dec) | Refinement proofs across typed inputs; no native weak memory | Supported types, refinements and trusted signatures | No use. Possible length invariants, but no new oracle for the iterator. |
| [Prusti v-2026-11-27-1309](https://github.com/prusti/prusti/tree/v-2026-11-27-1309) (Dec) | Deductive Viper contracts for supported sequential Rust | Loop invariants, external functions, overflow settings | Not tried on Ritsu here. A lock model must state the release and poisoning premises. |
| [Aeneas f06cd91e15](https://github.com/AeneasVerif/aeneas/tree/f06cd91e15) (Dec) | Translates supported safe Rust to functional definitions; universal only after backend proofs | Translation subset, external semantics and termination | No use. Wrong target for unsafe cells and native atomics. |
| [Bolero 0.13.7](https://crates.io/crates/bolero/0.13.7) ([Nov](https://github.com/camshaft/bolero)) | Generated or coverage-guided samples; native execution | Backend, corpus, bytes and budget | Not tried on Ritsu here. The 18 existing libFuzzer targets identify properties an independent driver could check. |
| [proptest 1.12.0](https://crates.io/crates/proptest/1.12.0) + [state machine 0.9.0](https://crates.io/crates/proptest-state-machine/0.9.0) (Oct) | Sampled, shrunk values or sequential action traces, native | Cases, sizes, generator, reference relation | proptest already used; not the extension. Use existing `Spec` and fragmented mask property before adding it. |
| [cargo-mutants 27.1.0](https://github.com/sourcefrog/cargo-mutants/releases/tag/v27.1.0) (Dec) | Test sensitivity, not correctness; test binary memory model | Operators, files, timeout and tests | Five areas in sevenths plus separate callback swaps. No guarantee against omitted faults or equivalent edits. |
| [Sanitizers](https://doc.rust-lang.org/nightly/unstable-book/compiler-flags/sanitizer.html), [Rust nightly](https://github.com/rust-lang/rust/commit/543beefeb) 1.103.0 / LLVM 23.1.8 (Dec) | Native samples; TSan happens-before races, ASan invalid memory accesses | Instrumentation including std, platform, inputs, schedules | TSan on real channel/lock/oneshot threads, not stack-switching models. ASan useful at native boundaries, not proof of pinning. |
| [cargo-careful 0.4.10](https://github.com/RalfJung/cargo-careful/releases/tag/v0.4.10) (Oct) | Nightly native executions with extra checks including rebuilt std | Tests, enabled checks and targets | Not tried on Ritsu here. A passing sample would be additional evidence, not schedule exploration. |
| [Lincheck 4.0](https://github.com/JetBrains/lincheck/releases/tag/lincheck-4.0) (Dec), style only | Search for a sequential explanation of a finite concurrent history; generator determines memory behavior | Logged intervals, legal pending operations, spec and search limit | Rust [checker](checking.md), not JVM library; 2 million search steps then panic. No service guarantee for parked calls. |
| [Deterministic simulation](../crates/ritsu-check/src/sim.rs) 0.1.0 at `952b045c` (Dec) | Sampled replay, virtual clock, SC Shuttle workers | Seed, turns, injected faults and simulated world | Existing sockets, repeats, short reads and stalls; kernel semantics and real elapsed time absent. |
| [iRC11 d2b273e8](https://github.com/verus-lang/verus/tree/d2b273e8d5831a607c144597d57e885f8050d34a) (Nov snapshot) | Deductive weak-memory histories and thread views | Relations, order projection, identity and history premises | Existing release chains and new worker token. Not a proof that Rust or hardware generates these histories. |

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

### Unsafe inventory

The lexical [source gate](unsafe-sites.txt) finds eight unsafe operations or
impls (the other lines are lint declarations). List each here; logical
ownership, pinning and scheduling are not consequences of a CBMC pass.

| Site | Check or reason it is not a Kani claim |
| --- | --- |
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
