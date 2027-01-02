# Static cost checks: artifact witnesses, not a runtime gate

Keep the [existing instruction, allocation and syscall limits](zero-cost-checks.md)
and the [unsafe and atomic source inventories](tcb.md). Use the optional
[`costlint.py`](../scripts/costlint.py) to find a concrete emitted-code witness
or an unresolved edge when reviewing a change. Do not gate CI on the probe:
ordinary release artifacts do not give a complete stack bound, and an indirect
poll can hide arbitrary work. Do not publish a crate or add a runtime dependency.

## Bar and controls

The follow-up fixed these targets before rerunning the controls: identify every
planted allocator, transitive and inlined panic, lock, outlined atomic, zero-RMW
and stack budget violation; report no false alarm on the paired clean leaf,
inline neighbour, generic instances and bounded source look-alikes. Unresolved
calls, stripped builds, absent symbols and uninstantiated types may not pass.
Require results without gaps for 8 of 10 real function policies, at least 50%
right for each source-hint family (unclear counts against it), and under 120 s for
source or linked-artifact inspection, not for the initial build. Run x86-64 and
ARM64 in Linux ELF and macOS Mach-O, using stable or a pinned nightly. A finding
must name a location, a cause and an action. Compare the output with both
source and release instructions before accepting a hint. This is a fixed-code
screen, not a test of scheduling or a latency benchmark.

Control: `22983cfe7de61022632b88e1e850dc77b42aa344140804f40752f39d6e6c002b`.
The four release fixture images were built and decoded on one ARM64 Mac with
stable Rust 1.101.0 (`4fe83d837`, LLVM 23.1.8), Clang/LLVM tools 21.0.0,
and Python 3.13. Linux was musl, cross-linked with `rust-lld`. No Linux or
x86-64 code needed to execute to check its instructions. This covers file
formats and code generators, not native execution on four machines.

## Existing tools: observed, not inferred from feature lists

| Tool at tested version | Result and useful part | Against the bar |
| --- | --- | --- |
| Clippy and rustc 1.101.0 | `cargo +stable clippy --locked -p ritsu-core-proto --lib` with `unnecessary_box_returns`, `large_stack_frames`, `large_futures`, `undocumented_unsafe_blocks`, `multiple_unsafe_ops_per_block`, `unsafe_code`, and `unsafe_op_in_unsafe_fn` at warn exited 0 in 4.51 s; no diagnostics. Keep the existing default `boxed_local`, `useless_vec`, `redundant_allocation`, `unnecessary_box_pin`, `unused_unsafe`, and the crate's deny on unsafe operations in unsafe functions. | No useful new opt-in signal in this cut. `unsafe_code` can be suppressed by the site's existing allow, and Clippy's stack estimate is not the linked frame or a transitive bound. |
| Stable MIR and LLVM remarks | `rustc -O -g -Cremark=inline --emit=llvm-ir` showed both `Box::new` inside the planted allocator and the compiler's inlining reasons; optimized LLVM IR had `atomicrmw`. `--emit=mir` shows `PointerCoercion(ReifyFnPointer, …)` and the boxed `Fn::call` in the real stdin path. | Useful upstream of the linker; neither records every instantiated release body or explains missed dyn optimizations after linking. Stable's LLVM `--stack-size-section` flag produced no records in the Rust fixture. |
| [cargo-show-asm 0.2.65](https://crates.io/crates/cargo-show-asm/0.2.65) | `cargo asm --bin cost-fixture -c 1 cost_transitive` showed the call and its lowering. `cargo asm -p ritsu --lib --mir '::fill' 5` showed the dynamic call; the first Rust-style name did not resolve in the MIR selector. | Keep for manual compiler output, not a verdict on a separately linked artifact. |
| [cargo-remark 0.1.2](https://crates.io/crates/cargo-remark/0.1.2) | `cargo +nightly remark build` on 1.103.0-nightly (`543beefeb`) generated the report from the fixture in under 1 s after install. Stable remarks already answered the inlining question. | Reports optimizer decisions, not allocator, panic, RMW or stack budgets on a shipped image. No requirement to add it. |
| [jonesy 2.0.1](https://crates.io/crates/jonesy/2.0.1) | From the fixture package, `jonesy --max-threads 2 --format json --bin target/release/cost-fixture` reported seven points in 0.17 s, including `cost_transitive`; it separates causes and gives file locations. Running by artifact path at workspace root was refused; copying an image built from a source outside the fixture package produced zero project points, not a valid clean control. | Use its real package-aware panic report on demand; no measured guarantee that an unresolved indirect call makes the named assertion unknown, and the other rules are out of scope. |
| [no-panic 0.1.38](https://crates.io/crates/no-panic/0.1.38) | Native optimized `#[no_panic]` function linked for a wrapping addition (0); adding a conditional panic failed the link (101) and named the function. | Strong, narrow per-function build assertion where annotations and the unwind build are intentional; no artifact-only policy or other costs. |
| [cargo-call-stack 0.1.16](https://crates.io/crates/cargo-call-stack/0.1.16) | Installed with stable, but refused stable and the available nightly (both 1); it asks for nightly-2023-11-13. | Its per-function frame metadata and incomplete-call-graph reporting are the right reference; it did not analyze this toolchain or the workspace's release binary. |
| [Dylint / cargo-dylint 6.8.0](https://crates.io/crates/dylint/6.8.0) | `cargo dylint list` found no libraries; `--all --fail-on-no-libraries --no-deps -p ritsu-core-proto` refused the run (1), rather than claiming a clean scan. | A way to host a custom typed lint, not an existing cost lint; adds a compiler-specific driver. Not selected over the syntax cut. |
| [cargo-geiger 0.14.0](https://crates.io/crates/cargo-geiger/0.14.0) | Refused the virtual workspace root (1); `cargo geiger --locked --output-format Json` in `crates/ritsu-core-proto` scanned the graph (0, 8.15 s, with dependency matching warnings). | Good dependency inventory; no evidence of an equivalent safe replacement. Keep the existing source inventory for drift. |
| [assert_no_alloc 1.1.2](https://crates.io/crates/assert_no_alloc/1.1.2) | Clean debug control exited 0, a `black_box(Box::new(3))` in the protected closure aborted (134); the normal release configuration exited 0 on the same fault because the guard is disabled by default. | Good executed-path check with an allocator and explicit configuration, not absence on unevaluated paths or the unchanged release artifact. Keep Ritsu's existing count harness. |
| [Kani 0.69.0](checkers.md#kani-coverage-and-limits), CBMC 6.11.0 | `bash scripts/check.sh kani --harness replace_one_waker_slot` exited 0 in 4.33 s; 0/266 failures, six unreachable; the pointer-offset control was refused for an out-of-object access. | Keep bounded evidence for the unsafe implementation and its exact harness; it does not discover safe substitutes or establish codegen costs. |

No upstream tool code was copied. The artifact probe uses Capstone for instruction
operands, pyelftools for DWARF/ELF and LIEF for Mach-O. `llvm-nm` supplies
demangled symbols. Only the [defect lints](defect-lints.md) keep the Tree-sitter frontend. These are development
inputs only. The [burst collector](https://github.com/mkusaka/ritsu/blob/dee4cf9df21dd29eab035c7cf76b7f2aedd1d559e7694948206f33cb68fe4db1/perf/atomic_sites.py)
answers a different question: it instruments the Rust library and counts
*executed* operations, including unsuccessful CAS and Linux mutex fast paths.
Its executable is not a production timing control. `same-code.sh` compares
whole emitted code of two builds, which can be useful when both inline alike.

## Artifact readout

A policy line is a regular expression over raw/demangled symbols and DWARF
names, then semicolon-separated `alloc`, `panic`, `lock`, `outline`, `rmw<=N`
or `stack<=N`. Each matched body is checked separately; aliased symbols at one
address share a body. The screen follows direct calls and tail branches, plus
x86-64 relative ELF relocations to known bodies in loader-sealed RELRO slots.
It reads inline range and abstract-origin information, retaining all distinct
emitted generic bodies. An inline-only match can witness a cost in its ranges
but cannot prove absence. A register/vtable edge, import body, missing range,
missing symbol or absent instantiation is unknown. Imported names can witness a
forbidden symbol without disclosing the imported implementation.

`PASS` applies only to the supported machine-side rule and the graph read by
this tool. `FAIL` reports an instruction/site chain or a refused budget, not
necessarily executed work; branches, panic cleanup and runtime startup edges
are included. The named allocator, panic, and lock checks are not a semantic
recognizer for a custom allocator, panic strategy or lock. Results for inlined
stdlib locks depend on compiler DWARF and recognizable names. `rmw` counts
unique reachable *instruction sites*, not operations per execution or call:
LL/SC and LSE alternatives both count and a loop may revisit one site without
bound. `stack` needs LLVM `.stack_sizes` in all reachable bodies, adds an x86-64
red-zone/return-slot allowance, and refuses cycles or opaque callees. It does
not infer stack use from unwind tables; Linux normally omitted records, and
this trial did not establish a Mach-O stack bound. Absence of a record is not
zero. The run-time heap and stack meter is a separate `exp/memory-assert`
experiment: the two measurements cover executed paths and cannot prove a
static bound on others. The tool exits 0 for a fully passing policy, 1 for a
refusal without any unknowns, and 2 if any unknown is present.

### Ten real runtime functions

[Policy used](../scripts/checkers/cost_runtime.policy): two intentionally
strict questions per root, compiled from the existing moving-core `runtime`
integration target. These are not proposed limits and the test binary is not a
profile. A failure for an inactive path is not evidence about a common case.

| Root | ARM64 Linux evidence | x86-64 Linux evidence |
| --- | --- | --- |
| `runtime::run_worker` | Outlined helper reachable; stack unknown. | Indirect edges and stack unknown. |
| `Shared::offer` | Outlined atomics; allocation reachable in part of the transitive graph. | Allocation witness; unresolved branches. |
| `Locked::push_woken` | Outlined helper via inlined queue code; nonzero RMW sites. | Nonzero locked sites; not a per-enqueue count. |
| `runtime::run_limited` | Both outlined overhead and a timer-queue lock reachable. | Same named lock; graph not closed. |
| `Shared::retire` | Outlined CAS and panic cleanup reachable. | Cleanup witness; indirect branch leaves the rest unknown. |
| `room::Part::look` | `__aarch64_ldset8_acq_rel`, with two static RMW sites in the helper's alternative paths. | Inline locked sites with additional reachable code; not an instruction count per invocation. |
| `Duty::park::<Asleep>` | Lock evidence; no complete stack metadata. | No complete stack bound; follow the condition-variable path separately. |
| `Runnable<Header>::run` | Inlined instances include cases with outlined operations. | Dynamic task poll remains opaque; a fully passing policy is not justified. |
| `runtime::Signal::wake` | Outlined helper reachable; allocation witness is transitive. | Allocation witness; unresolved edges. |
| `room::Delivery::wake` | Outlined helper and panic cleanup reachable. | Cleanup witness and unresolved callees, not a panic-free claim. |

Both runs exited 2. Even counting a row with two refusals as resolved despite
unexplored code behind them, only 7/10 ARM64 and 0/10 x86-64 roots had a
verdict for every reported instance and rule (21.25 and 19.96 s respectively).

The useful lead is `Part::look`: its source is a `fetch_or(0, AcqRel)` on the
stock word, and the portable ARM64 code calls an outlined helper even for the
zero operand. Do not change the operation to a load here: the source ordering
inventory and the stock proof specify the operation, not just the value.
Likewise, the lock reachable through `run_limited` is from the timer path;
that does not establish one lock per task turn. For the gate, use actual
counts on a controlled workload and keep the existing proof assumptions.

## Source and dynamic dispatch

The discontinued source trial had no name, type, cfg, escape or whole-crate inference.
It accepted only simple scalar Box/Arc local dereferences, literal `vec!` arrays
with bounded integer indexing, explicit local trait object or function pointer
bindings with direct uses, and a short list of unsafe-to-checked operation
pairs. It printed `REVIEW`, never `PASS`. Across `crates/` (including test sources)
it finished in 3.85 s and returned **no final hints** on this revision; the
planted source cases still fired. Thus no production precision estimate meets
the bar. In particular, none of the Box/Vec/Arc constructors in the moving-core
scan landed in the small cut; a capacity is not a bound, and a local name in an
async function can still increase the stored future. In `stdio::Input::fill`,
the apparent local Vec is 8 KiB and becomes `buffer.bytes`; it is **wrong** to
suggest moving it to a local stack array. The production stdin source Box is a
box of a zero-sized function item before erasure, not an allocation-saving hit.

Broad source matches from earlier rounds, each manually reviewed:

| Hit | Grade and explanation |
| --- | --- |
| `ritsu/channel/rendezvous.rs::blocking_clone` | Wrong: `Waker::from(Arc<Wake>)` does not run the injected destructor on every clone's retirement. |
| `ritsu-core-proto/room.rs::a_take_retires_the_unused_waker_after_unlocking` | Wrong: injected behavior on clone and per-waker retirement is the test. |
| `ritsu-core-proto/tests/room_loom.rs::a_refunded_poll_rechecks_after_cloning_a_fresh_waker` | Wrong: the second clone triggers close; `Wake` has no clone hook. |
| `ritsu-core-proto/task/cell.rs::Owned::with` | Wrong as a drop-in safe change: there is already a bounded production Kani client and an exclusive-access protocol; a standard lock would change the cost/contract, and no compatible `verus-memory` type supplies this API. |
| `ritsu-core-proto/task.rs::poll_future` pin construction | Unclear: projection must start from a pinned owner and preserve destruction; the [projection harness](checkers.md#kani-coverage-and-limits) tests a particular unmoved slot, not a safe rewrite. |
| `ritsu-core-proto/tests/task_history.rs::Script::poll` | Wrong: zero-argument `Pin::get_unchecked_mut` is not a checked slice access; a separate pin projection would require revisiting the fixture. |
| `ritsu-core-proto/runtime/retirement.rs::a_destructor_outside_can_end_the_runtime` | Wrong: the array contains three deliberately different actions reused by the same test driver. A typed array is not one coercion. |

The manual dyn review joined source constructors and MIR with actual linked
code. It is not a closed-world type query: macro expansion and public generic
clients are outside the syntax cut. Representative exclusions: `Runnable` and
`Reference` erase multiple user futures for the scheduler queue; the local
executor's `Pin<Box<dyn Run>>` also keeps storage heterogeneous; `BoxRun` in the
supervisor erases user-provided future types; `Arc<dyn Receipt>` bridges multiple
join implementations without pushing a backend type into the handle API;
Hyper's boxed `Sleep` is required by the foreign trait. `spawned::watch` has two
private callers using different `JoinError` types across runtime crates; a
function-item specialization may be possible, but it is **unclear** without a
linked witness and a size check. These are not needless-dispatch findings.

Two independent `ritsu` stdio interventions (both dropped by the owner):

| Candidate and source evidence | Linked observation and disposition |
| --- | --- |
| `Input::source`: production constructs `Input::new(receive)`; the other two constructors are capturing test callbacks. MIR calls erased `Fn::call`. Trial: a private `Source::Stdin` and test-only `Source::Test`; no generic propagation and no change to public signatures. | The `isolated` specialization for `fill` fell from three `blr` sites to one; the removed pair includes the real source call, not the later cleanup callback. Test executable text 789,936 → 789,552 bytes (−384). The target compiled and the 300,000-byte stdio echo test passed; observed slower time did not appear in the small paired screen. The codegen finding was real, but it was not worth a product change without a demonstrated runtime gain; no heap saving claimed. |
| `stdio::write`: the only production coercions are the two captureless closures in `output!(Stdout, ...)` and `output!(Stderr, ...)`. Trial: replace `fn(&[u8])` with `impl FnOnce(&[u8]) + Send + 'static`. | The private generic spreads through `Pool::submit_wait` and its channel/future/drop glue; two distinct linked specializations. Text 789,936 → 796,336 bytes (+6,400) and the same echo test passed. **Wrong to call needless on these data**: the shared body avoids code duplication. No full clean-build compile-time or portable latency claim. |

Three cached single-test builds took 22.39 / 10.61 / 8.90 s in that order
(the first built dependencies; these are not compile-time comparisons).
Four interleaved repetitions per intervention and eight same-binary controls
had medians 11.895 / 13.660 / 12.282 ms respectively; the unchanged control
ranged from 9.587 to 18.347 ms. These include process startup and run on a
loaded Mac. They do not detect small regressions. To reproduce the functional
cut use `CARGO_PROFILE_RELEASE_DEBUG=2 cargo +stable test --release --locked -p
ritsu --test stdio input_reaches_output_unchanged -- --exact`; inspect `size -m`
and `llvm-objdump -d --demangle` for the matching executable. The two trial
edits leave panic isolation and cancellation handling in place; no
cancellation-specific test was run against the variants.

## Rounds and verdict

| Round | Evidence | Disposition |
| --- | --- | --- |
| False alarms first | Unrestricted unsafe suggestions gave 0 right / 4 wrong / 1 unclear, and the broader follow-up found two more wrong matches (array of function pointers and pin access). Inline selection originally scanned the entire enclosing body; the clean inline neighbour of the planted panic now has no false refusal. | Cut the broad unsafe and dynamic suggestions to exact syntactic cases and scan DWARF inline ranges, not sibling ranges. |
| Missed faults | Initial ELF x86-64 missed allocator, transitive allocator, and the transitive/inlined panic assertions behind sealed GOT edges. Resolving only fixed RELRO entries found all four. Four target controls now recognize the generic bodies, known faults and real indirect branch; the default ARM64 musl helper is detected. Clang-produced ELF stack records reject 256 and accept 1,024 for a conservative 528-byte bound on both architectures, and the dynamic control is unknown. | Keep evidence; Mach-O stack still unknown and real roots are not closed. |
| Time | Prefiltering irrelevant `let` initializers reduced the source pass from 15.42 to 3.85 s. Tightening the `Runnable::run` selector removed 35 unrelated ARM64 matches and lowered that screen from 29.27 to 21.25 s. Final four-target fixture replay including builds took 8.54 s. | Below 120 s on these inputs. |
| No-gain 1: source | Requiring an index argument and excluding arrays of function pointers removed two false hints. Production right hits stayed at zero. | No new usable heap, dyn or unsafe replacement hint. |
| No-gain 2: stack | Mach-O with pinned nightly `-Z emit-stack-sizes --emit=obj` compiled (0), but emitted no stack-size section, like stable. Real closed-policy counts remained short. | Stop at the missed quality bar rather than weakening it. |

**CI:** keep the existing count and source gates, not this prototype. **On
demand:** use the artifact witness screen, normal compiler diagnostics,
`cargo-show-asm`, and package-scoped Jonesy for the questions they answer.
**Drop:** the syntax-only heap/unsafe/dyn advice (zero usable hits) and both
stdio changes. The [shared MIR trial](defect-lints-recall.md#callback-analysis-compiler-witnesses-are-not-a-role-model)
recovered 5/10 historical callback defects and found zero actionable reports
out of 86 candidates on the current code. It was rejected, so there is no
second frontend and these cost-hint families stay refused. The reusable-crates survey overlaps in
instruction counts (Gungraun 0.19.0), allocation meters (stats_alloc 0.1.10,
allocation-counter 0.8.1 and dhat 0.3.3), and a lexical atomic inventory; none
supply these emitted-artifact witnesses. Pairing/validation and pacing belong
to their existing experiment harnesses; profiles and correctness patterns
are separate lanes. Do not extract this code before there is a second user
with the same policy and unknown semantics.

## Replay

Use a disposable Python 3.13 venv and LLVM tools (`llvm-nm`, `llvm-objcopy`,
Clang, `ld.lld` on PATH). Linux releases need symbols and DWARF; for macOS
build `-Csplit-debuginfo=packed` and keep the UUID-matching adjacent dSYM.
Rust's stable target components provide the musl C runtime; using the host
`cc` for the Linux build failed, and `rust-lld` fixed it.

```sh
python3 -m venv .tools/costlint
. .tools/costlint/bin/activate
pip install capstone==5.0.7 pyelftools==0.32 lief==0.17.6
rustup target add --toolchain stable aarch64-unknown-linux-musl x86_64-unknown-linux-musl x86_64-apple-darwin
python scripts/test-costlint.py aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-musl x86_64-unknown-linux-musl
triple=aarch64-unknown-linux-musl # repeat on x86_64-unknown-linux-musl
CARGO_PROFILE_RELEASE_DEBUG=2 cargo +stable rustc --release --locked -p ritsu-core-proto --test runtime \
  --target "$triple" -- -Clinker=rust-lld -Clinker-flavor=ld.lld
python scripts/costlint.py artifact RELEASE_RUNTIME_TEST scripts/checkers/cost_runtime.policy
```

The fixture corpus needs no Ritsu dependency. It includes two concrete
instances, an uninstantiated generic, a stripped/missing-DWARF image, an
opaque function pointer, a clean inline neighbour and source-level
look-alikes. The next useful trial is a small explicit caller boundary that
still names real code and a separately counted workload that can show whether
an emitted witness is on an executed hot path.

## Two path-sensitive rounds

This records the rejected branch trial. The extended checker and policy were
not integrated; the current tool retains its whole-artifact interface.

Before trying the two rounds, keep the same ten functions, stable 1.101.0,
and both Linux musl architectures; require 8/10 complete useful policies on
**each** architecture, all planted faults found, no false alarms on clean
controls, and under 120 s per image. A policy counts as useful here only if
both a named-lock query and the simple-path RMW budget return `pass` or `over`
for every emitted instance. Eight is a deliberately strict probe budget,
not a product regression limit. A row with an unresolved alternative does
not qualify even if another rule found a witness there.

Prefix a row with `allow`, `warn` or `deny`, then `all`, `normal`, `panic`,
`unwind` or `cold`. Results are `pass`, `over`, `inconclusive` or `not found`.
`deny` exits 1 for `over` and 2 for unresolved or absent evidence; configuration
and unused assumptions are errors (2) regardless of level. `warn` reports without failing the process. `allow` also suppresses `over`
unless a site assumption needs a receipt. Neither changes an inconclusive
result into a pass.

- `normal` uses direct fallthrough, branch, call and return edges, prunes
  recognizable noreturn calls, and does not introduce DWARF landing-pad edges.
  `panic` selects paths to a named panic sink in the selected body; it is not
  a whole-program no-unwind proof. `unwind` enters only from decoded ELF
  LSDA landing pads. Unrecognized or absent landing-pad metadata is
  inconclusive, including on Mach-O. `cold` uses an explicit cold symbol or
  section boundary, not address distance or sampled frequency. For a call to
  such a boundary, it measures through that cold call, not the remaining hot
  continuation.
- For `rmw<=N`, the bound is the largest number of RMW **instructions on a
  simple entry-to-exit path**. Sum consecutive operations; take the maximum
  across alternatives. A loop back to a dominating header cannot be part of
  a simple path; residual irreducible cycles are inconclusive. Inlined
  frames are keyed by DWARF instance, with costs attributed to those ranges
  in their enclosing function and their static callees. After an irreducible
  enclosing cycle, an inline projection can supply a conservative upper
  bound, but an over-limit projection is inconclusive, not a fault witness.
  An inlined instance that has no selected simple path is also inconclusive.
  Neither loops nor atomic retry frequency are bounded by this rule.
- A policy may exclude a particular opaque call or tail transfer. Bind it to
  the exact image, one owner symbol, a byte offset and the instruction bytes;
  a mismatch, duplicate or unused assumption refuses the policy. Each used
  exclusion is printed with its reason and the success says `pass under N
  assumptions`. This excludes cost rather than proving the callback free.
  Per-path stack policy remains unsupported; the original `all` stack rule
  still needs compiler frame records.

```text
image IMAGE_SHA256
assume cost_indirect +0x6 ffe0; user callback outside this budget
deny normal ^cost_indirect$; rmw<=0
```

Replace the digest and receipt with the exact image and instruction. The
[regression runner](../scripts/test-costlint.py) verifies the receipt, two
stale variants, an unused receipt and a clean configured pass on both ELF
architectures. It also plants an allocation only on each of the panic, unwind
and explicit cold paths: normal passes, the corresponding scoped rule says
`over`. A RMW diamond has a maximum of two, not three; the returning loop
control has one on a simple path. The four original target controls still
exercise symbol, generic, stack-record and opaque-edge behavior where
supported. These are static checks of the fixtures, not proofs about every
compiler or binary.

| Trial | ARM64 | x86-64 | What changed |
| --- | ---: | ---: | --- |
| A: branches, noreturn and landing pads | 0/10 (33.58 s) | 1/10 (48.62 s) | Panic/unwind/cold controls separate from ordinary returns; real indirect edges and enclosing cycles remain. |
| B: per-instance paths, conservative projection and exact opaque-call receipts | 1/10 (33.19 s) | 1/10 (25.23 s) | `Part::look` resolves on both; instruction-path count is one on each observed ARM64 instance and 1, 5 and 3 in the three x86-64 attribution cuts. |

The trial's [ten-root policy](https://github.com/mkusaka/ritsu/blob/29b44ef7b7ed94e0fac298cb0df05b03cbecf0dfe06d0832f6b1c0eab1c55820/scripts/checkers/cost_paths_runtime.policy) names the
same roots as before. In B the two task-run vtable sites in `run_worker` matched
on each architecture (ARM64 `+0x10ec` and `+0x11c8`, both `20013fd6`; x86-64
`+0x17c5` and `+0x18da`, both `ff5038`). `llvm-symbolizer --inlines` tied those
sites to `Runnable::run`; it distinguished the separate drop callbacks, which
were not excluded. The two images were `84a7058a5ec33efc4cd619b8cdc2ec1951c78e79ba5625d6269d8a52f7dfc1e79b`
(ARM64) and `5c2f86da6c07a723b8c2ae0ae07a4cc3dbe4dfdce79d189dd46f53d74decdc86`
(x86-64). The vtable receipts were **unused**: neither instance had an
identified simple normal path through its surrounding worker loop. Both
policies refused rather than turning the opaque calls into a pass. Elsewhere
`Signal::wake` and `Duty::park` did yield normal-path mutex witnesses on both
architectures, but not an RMW upper bound for either root. Keep the screen on
demand only. Identifying the right per-operation boundary mattered more than
adding more exclusions.

### What it could have caught in the burst gap

The [burst run](https://github.com/mkusaka/ritsu/blob/a74f9ceb731e7eaec82d0badc9e60cd76630643ce0143465b56b2340c025a446/docs/tokio-burst-gap.md)
reports **10.73 mutex acquisitions and 41.04 RMWs per reply** on the candidate
against 6.32 and 28.07 on Tokio. Those are dynamic median-host totals over
hundreds of thousands of replies. The static policy could have pointed at
normal-path mutex instructions and the outlined stock observation, or
refused a new RMW on a small, explicitly bounded function. It could **not**
notice or enforce the aggregate 10.73/41.04 per reply: one reply can involve
several task turns and workers, retried atomics, wakeups, shared background
work and callbacks. Excluding those callbacks makes that gap wider, not
smaller. A gate needs the counted workload (or an independently proved
composition of path frequencies and retries); use the static witnesses only
to pick interventions. No new CI limits follow from this trial.
