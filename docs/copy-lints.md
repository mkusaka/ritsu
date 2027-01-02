# Finding needless copies and clones

A source lint found a whole extra `Vec` copy in the moving-core HTTP echo
fixture, plus redundant ownership copies in tests. Enable two Clippy lints
where the findings were fixed. Neither counts anything in the release binary.
No runtime optimization or cost gate is proposed on the basis of these hits.

## Source screen

Baseline `aa667bd49ca78f7c19569d89e24928635fed32b5aba8b882d277f0d110b29901`,
macOS arm64, official stable 1.101.0 (`4fe83d837`). Count each source span
once, even if a test target or model imports the same file. A right hit names
work that can be removed without changing a contract or the purpose of a
fixture. A wrong hit suggests no such removal; an unclear hit needs codegen,
a lifetime review, or a trial. Enable a lint at half right, counting unclear
against it. No hits means precision is unmeasured.

```sh
cargo +stable clippy --locked --workspace --all-targets --all-features --message-format=json -- \
  -W clippy::redundant_clone -W clippy::implicit_clone -W clippy::unnecessary_to_owned \
  -W clippy::clone_on_ref_ptr -W clippy::assigning_clones -W clippy::cloned_instead_of_copied \
  -W clippy::needless_pass_by_value -W clippy::large_types_passed_by_value \
  -W clippy::trivially_copy_pass_by_ref -W clippy::large_enum_variant -W clippy::result_large_err \
  -W clippy::large_futures -W clippy::redundant_closure_for_method_calls -W clippy::clone_on_copy \
  -W clippy::iter_cloned_collect -W clippy::iter_overeager_cloned -W clippy::redundant_iter_cloned \
  -W clippy::manual_memcpy -W clippy::waker_clone_wake -W clippy::large_stack_arrays \
  -W clippy::large_stack_frames -W clippy::option_as_ref_cloned
```

| Lint | Right / wrong / unclear | Verdict |
| --- | ---: | --- |
| `redundant_clone` | 14 / 1 / 0 | Warn in `ritsu` and `ritsu-stress`. Their nine hits were last uses; tests still exercise the same payloads, cancellation and wakes. |
| `implicit_clone` | 1 / 0 / 0 | Warn in `ritsu-compat`. `Exchange::read_to_end` already returns the owned buffer; the echo can move it into the response. Clippy's suggested spelling, `.clone()`, would keep the copy. |
| `clone_on_ref_ptr` | 0 / 1252 / 0 | No gate: changing `.clone()` to `Arc::clone` (or the corresponding `Rc`/`Weak` form) leaves the operation in place. The syntax may help a reader identify the cost. |
| `assigning_clones` | 1 / 0 / 2 | No gate: the stress harness now skips cloning an equivalent waker via `clone_from`; the other two hits replace an `Option`, and a new spelling does not establish reuse or the same clone/drop callbacks. |
| `needless_pass_by_value` | 0 / 15 / 20 | No gate: a borrowed argument is not proof that an emitted move or an ownership acquisition goes away. See the review below. |
| `trivially_copy_pass_by_ref` | 0 / 0 / 4 | No gate: three checker helpers already receive references through the `Spec` interface, and the TLS record helper just reads two bytes of an existing five-byte array. Compare codegen rather than assume a saving. |
| `large_futures` | 0 / 0 / 4 | The two native replays, WebSocket stress dialogue and TLS cancellation join have inline sizes 17,520–25,072 bytes. They are test futures; boxing also allocates and size alone says nothing about executed moves. |
| `large_stack_arrays` | 0 / 12 / 0 | All hits are shared borrows of promotable constant arrays in fixtures (HTTP frame/field rejection, large socket writes and WebSocket cases), not evidence of actual stack allocation or copying. |
| `redundant_closure_for_method_calls` | 0 / 26 / 0 | Removing wrappers for methods such as `into_inner`, `is_finished`, `get` or `detach` does not remove a captured value or a clone in these hits. |
| Other requested and extra Clippy lints | 0 / 0 / 0 | Keep existing defaults, including `large_enum_variant`, `result_large_err` and `waker_clone_wake`. No opt-in from an empty sample. |

The five right `redundant_clone` hits left in reserved files are in the
moving core's `Exits::announce`, room test, Loom retry and scope wait, and in
HTTP's temporary accept-error fixture. In `groups.rs` removing the clone
would stop exercising a **cloned stale handle**; keep that control. A
last-use clone is not always redundant: keeping the original alive can be
part of what a test checks, and moving it can change destruction order.

The 15 wrong by-value hits are the worker-owned `drive` values (two),
`blocking`'s consumed pipe, the consumed spawn refusal in `stdio` and the
stress adapter, `CloseKind`, the four `marks` tokens, `Toll`, `RingAt`,
`Queued`, the readiness `Ticket` and the configured `Clock::alarm` waker
(which the test-clock path can consume). Borrowing tokens or owning values
instead can change what a caller can reuse or when it is dropped. The
remaining 20 are checker search inputs (two), replay assertions (one compat,
three runtime, one core and two WebSocket), core `sleep::find`,
`scope::places::attempt` and `sys::waited`, HTTP framing/driver/wait/state
helpers (seven spans), and WebSocket `Config`. Review their generated code
or establish the ownership saving at the caller before changing a signature.

Nightly 1.103.0 (`543beefeb`) with `-Zmove-size-limit=4096 -Wlarge-assignments`
gave no diagnostics for a fixture with `--emit=metadata` (exit 0), and two
8192-byte move warnings with `--emit=obj` (exit 0). The fixture passes an
8192-byte array into a non-inlined function returning `black_box(value)`;
its stable `-C opt-level=3 --emit=llvm-ir` output retained an 8192-byte
`llvm.memcpy`. Warning spots, IR and linked copies are different evidence.
A workspace `cargo check` is not a substitute for the nightly codegen sweep.

Dylint 6.8.0 listed no workspace libraries. The `--all --no-build
--fail-on-no-libraries --workspace` check refused (exit 1). Of the published
examples at [`d267fbd`](https://github.com/trailofbits/dylint/tree/d267fbd95187ee87e9e66794fa6c1ce58428b373/examples),
`redundant_reference` changes a stored reference to a copied field, and
`ref_aware_redundant_closure_for_method_calls` extends the method spelling
lint through `Option`; neither identifies a clone/drop pair. Their pinned
compiler is `nightly-2026-11-12` with `rustc-dev`. No Dylint library or nightly
workspace codegen run was completed; no zero-hit claim for either.

## Work the source screen cannot price

The [cost map](cost-map.md#what-we-count) already checks replies, records
executed `Ir` and linked-ELF RMW instructions, and separates startup using
`(2N - N) / N`. Its H2 cell is Hyper, H1 has no body, and it does not run TLS.
It does not record copy arguments or distinguish an `Arc` increment from
other RMW work. Its Linux-only entry point refused macOS (exit 2). The earlier
[TLS receive trial](receive.md#what-is-left-for-http11) removed a ciphertext
copy but added socket reads; copy bytes alone would have missed the trade.

Use the existing checked spawn and foreign-wake operations. Add reused H1
fixed and chunked bodies, native H2 streams alongside the Hyper control,
established TLS and masked WebSocket echoes. Include short and multi-frame
bodies and fragmented delivery. Pin main, the moving-core revision, compiler,
lockfiles and the harness. Use identical binaries with two labels first, at
least three valid interleaved pairs per host, separately on x86-64 and ARM64.
Record peer and worker work separately. Reject incomplete replies, missing
trace coverage, negative control failures and duplicate spread that crosses
1%; do not impute zeros. An intervention must reduce the intended counter and
save at least 1% of operation cost before a product change, without weakening
ownership, cancellation, byte validation, peer isolation or progress.

- In a separate diagnostic run count `memcpy` and `memmove` calls and their
  requested bytes at the caller. Validate with a fixed-size copy, overlapping
  move, no-copy control and a known inlined copy. A symbol hook misses inline
  loads/stores and local transfers that bypass it. Check the release map and
  keep that coverage gap explicit. The kernel/userspace boundary is separate.
- Count strong increments and matching drops by site in a separate instrumented
  build of the Rust library; include `Waker` vtables backed by `Arc`, and label
  custom refcounts separately. A before/after strong count cannot see a pair
  that balances inside the measured block. Compare ordinary release
  instruction and RMW slopes; instrumented timings are not product results.
- Proposed rule for the [linked symbol reader](https://github.com/mkusaka/ritsu/blob/92f6857fed91a02d5b257767ec08c4ee1b50f3b61330c932a468711253c6b86e/docs/static-cost-checks.md#artifact-readout):
  `memcpy<=N` means maximum recovered length, **per direct call site**, for
  `memcpy` and `memmove` in the requested scope. Accept only a constant reaching
  the ABI length argument on every incoming path; an opaque edge, dynamic
  length or missing body is inconclusive, and zero limits do not cover inlined
  or unrecognized copies. Use one clean leaf, one oversized constant and one
  unknown length as controls before any gate. Do not fork the reader.
- Proposed extension to [memory assertions](https://github.com/mkusaka/ritsu/blob/8cfbf7d7753a79e152c786be49065625f25f1615c24c723a0d3cff384f93c668/docs/memory-assertions.md#scoped-heap-assertions),
  using the [common guard rules](https://github.com/mkusaka/ritsu/blob/2ebcf260b06a208e55a993e72b891bf7bc723516fdd5d05c94627b89a7ff6826/docs/finding-guards.md#adopt-a-guard):
  a deterministic named block with setup outside the meter, a copy-byte
  budget and zero strong increments in the covered paths. Reuse its
  `Level` and `Verdict`; select workers explicitly, as the heap windows do.
  Plant each fault independently; a symbol-only hook cannot certify that
  an arbitrary block makes no copies. Test the optimized opt-in build and
  compare the relevant normal release binary with and without the assertion.
  Check the runtime unsafe inventory and run Miri where supported. The
  [standalone guard trial](#block-assertion) reuses the shared test scope;
  installing it on a Ritsu operation requires a qualified measurement.

## Linked copy pilot

Run `python3 perf/test_copy_sites.py` and `python3 perf/copy-sites.py --n 200`
with Linux binutils and a GNU-compatible linker, or dispatch the
[function cost map](../.github/workflows/cost-map.yml) with `copies=true`.
`configured_x86=true` can use the configured short runner for a diagnostic
pilot; keep that result out of standard-runner qualification. The receipt
records the actual runner environment. This reuses the checked spawn, wake, H1, Hyper H2 and WS operations for the
fixed and moving cores. The `cost-sites` build also checks reused H1 fixed
and chunked uploads, TLS record echo and masked WebSocket echo with 16,385
payload bytes per operation. The peer checks every reply. N/2N uses one
warm-up operation in each process to subtract the setup, not to prove that
startup was identical. `h2` exercises Hyper on both schedulers;
`h2-native` checks a multi-frame body and response through `serve_requests`
on the public runtime. Select `trial=public-pair` to build the same harness
against fixed `9807ea79` and moving `a105ab10` public revisions on each
runner. Locally this is `--core ritsu --public-pair FIXED MOVING`. The full
archived revisions appear in the receipt; unrelated differences between
those revisions prevent attributing any delta to the scheduler alone. The
macOS payload smoke test passed on both archives (0, 0).

The diagnostic executable links `--wrap=memcpy` and `--wrap=memmove`, so it
counts calls to those symbols resolved by the executable's linker, including
compiler-generated calls. It does not see inlined byte copies, compiler
helpers with other names or private copies within libraries. Third argument
bytes are requested bytes, not hardware traffic. A known return address is
credited to a function only if it follows a direct call to that wrapper in
this image. Other rows either show the containing return frame without a
call PC (for example after an indirect call or tail transfer), or stay
unresolved. `main` includes the peer and coordinator; `other` includes
workers and helpers.
Retain signed N/2N slopes; excess noise needs a new run, not a clamp. Do not
use this synchronized probe for timing or to count its own RMW instructions.
Use `python3 perf/copy-sites.py --plain` on the same workloads for ordinary
optimized linked-ELF instruction and RMW counts. It reuses the cost-map
Callgrind parser; instructions include the blocking peer and libraries, and
RMW counts cover the linked executable only. Keep that image and its digest
separate from both instrumented images.

The optimized control checks a 96-byte copy, a 31-byte overlapping move,
a 24-byte copy from another thread and code with no wrapped calls. The
macOS SDK's fortified macros first collided with the control's macro
bindings (1); the corrected portable control, trace reader and return-PC
fixture passed (0). macOS explicitly calls the shim in the control; the
[public-facade job](#public-facade-copy-coverage) supplies Linux linker and
workload evidence.

## Arc site pilot

`python3 perf/copy-sites.py --arcs` uses the same workloads with a different
binary. It copies the pinned compiler's `rust-src` to a temporary directory,
probes the existing `Arc::clone` add and `Arc::drop` subtract, and rebuilds
`std` with that copy. The probe never dereferences an allocation address or
prints it. It records clone/drop counts at the caller PC. `arc-pair` is a
**candidate**: adjacent Arc events on the same thread, same allocation,
clone then drop, with the strong count restored. Retain both PCs. Other
threads, pre-existing handles and task switches mean this cannot identify
which handle was dropped. It misses clones handled by other mechanisms and
pairs separated by an intervening observed Arc event. Weak upgrades, custom
counts, and RMWs from the probe itself must not be read as clone traffic.

The compiled controls plant one candidate and two look-alikes with a changed
allocation or count; they keep both PCs only for the candidate. An optimized
standalone Rust test under the patched stable sysroot passed on macOS arm64
(exit 0); its process trace contained adds, drops and candidate pairs, with
libtest traffic included. The Ritsu measurements below use Linux. The
diagnostic sysroot and C hook are not dependencies of a normal release.

## Block assertion

The test-only `assert_copy_budget!("name", bytes, { work() })` fixture
checks linker-visible copy bytes and zero `Arc::clone` increments on the
current thread, not arbitrary inline copies, child tasks or alternate
refcount implementations. It uses the shared memassert `Scope`, `Level`,
`Metric` and `Verdict` from the pinned test-support source. The copy counters
arm only inside that scope after setup and clear during unwinding. Nested
copy windows are rejected rather than giving a misleading zero. The patched
sysroot, C shim and test macro are not Cargo dependencies of Ritsu.

Run `python3 perf/test_copy_guard.py release-erasure` or `native` with stable
and its `rust-src` component. The optimized control plants one exact-size copy,
one copy-byte budget failure, one balanced clone/drop, and an unwind. The
macro fixture calls the copy wrapper explicitly; the separate C control
checks Linux linker interception. `miri`
runs the Rust budget decision without foreign hooks. The normal release
fixture had identical `nm` and `objdump` listings with the guard feature off
and with the feature on but the test target disabled (exit 0). No runtime
unsafe site changed. This is not a guarantee about builds that deliberately
link the test shim.

The [costgate ledger](https://github.com/mkusaka/ritsu/blob/d11434cbfe7fcdf7071d1a6fc50ada0d95054b15f3a6da3334cb3cb4819a5e6c/docs/zero-cost-checks.md#fixed-window-operation-costs)
qualifies per-window limits with separate runner boots and held-out controls.
Its `bytes` unit means allocator-requested bytes, not linked copy bytes;
`rmw` is not an Arc counter. `trial=gate-event-receipts` reads `linked-copy-bytes`
and `arc-increments` inside the pinned costgate window without using that
instrumented executable to price instructions. It requires the existing
channel control to add exactly one Arc increment per turn, and an explicit
copy to add exactly 32 bytes in its window. Foreign work and inlined copies
are still excluded. The [hosted receipt job](https://github.com/mkusaka/ritsu/actions/runs/53289399034)
and [configured-x86 diagnostic](https://github.com/mkusaka/ritsu/actions/runs/53290818621)
are separate. Extend the ledger only after exact repeats on deterministic
cells and hosted qualification; do not set a zero limit from missing coverage.

### Diagnostic costgate ledger

The configured and hosted x86 jobs both passed the two planted controls.
All 16 owner/operation cells matched exactly across both x86 hosts and all
six rounds. ARM64 job `165030154911` failed before sampling: GNU ld searched
glibc's nonshared archive before the hook object, leaving `atexit` unresolved.
With libc after the hook, [hosted ARM64 job 165040326654](https://github.com/mkusaka/ritsu/actions/runs/53292634412/job/165040326654)
passed both controls and repeated exactly in all 16 cells over three rounds.
Arc increments matched x86; several linked copy sizes differed as expected
from code generation. These are observations per 16-turn window (H1 reuse
uses 32 minus 16), not product limits. Setup inside the measured window can
contribute even when individual turns perform no linked copy.

| Operation | Linked copy bytes, x86; ARM64 (fixed / moving) | Arc increments, both architectures (fixed / moving) |
| --- | ---: | ---: |
| Spawn (local executor) | 368 / 736; 368 / 736 | 50 / 51 |
| Wake | 368 / 736; 368 / 736 | 2 / 3 |
| Channel | 368 / 736; 368 / 736 | 2 / 3 |
| H1 reuse, one header | 30,960 / 30,960; 20,336 / 20,336 | 178 / 178 |
| H1 reuse, small body | 31,696 / 31,696; 21,072 / 21,072 | 226 / 226 |
| H2 codec stream | 3,648 / 3,648; 1,344 / 1,344 | 1 / 2 |
| WebSocket message | 3,720 / 5,392; 3,576 / 5,248 | 50 / 51 |
| TLS record | 26,096 / 26,944; 2,928 / 3,776 | 113 / 114 |

## First x86-64 workload readout

[Run 53284937966](https://github.com/mkusaka/ritsu/actions/runs/53284937966),
`771f2756`, self-hosted AMD Ryzen 9 7950X3D x86-64, stable 1.101.0.
`arc-sites.tsv` and `plain-sites.tsv` in `cost-map-ubuntu-24.04` each have
57 complete slopes: three rounds of 32/64 checked operations in 19 cells.
The columns below give medians per operation (all threads). Candidate pairs
are not necessarily needless clones; the prototype arm is the in-tree
moving-core prototype, not yet the archived moving public facade.

| Cell | Fixed add / drop / pair | Prototype add / drop / pair | Fixed Ir / RMW | Prototype Ir / RMW |
| --- | ---: | ---: | ---: | ---: |
| Spawn and join | 4.97 / 7.97 / 1.00 | 5.28 / 6.28 / −0.28 | 3,289 / 87.13 | 2,263 / 51.13 |
| Foreign wake | 3.00 / 4.00 / 0.41 | 4.03 / 4.00 / 1.06 | 1,400 / 41.31 | 1,787 / 46.59 |
| H1 GET | 5.50 / 6.38 / 2.66 | 8.16 / 8.16 / 4.03 | 27,290 / 20.94 | 22,671 / 79.09 |
| H1 fixed upload | 13.31 / 16.66 / 5.69 | 8.19 / 8.19 / 4.09 | 182,714 / 56.50 | 171,717 / 94.56 |
| H1 chunked upload | 14.13 / 17.72 / 5.84 | 8.13 / 8.13 / 4.03 | 206,631 / 70.03 | 194,951 / 105.38 |
| Hyper H2 | 22.97 / 29.34 / 8.53 | 19.97 / 20.97 / 8.94 | 70,435 / 238.66 | 69,247 / 199.00 |
| Native H2 upload | 74.25 / 92.84 / 30.63 | Not sampled | 285,465 / 544.13 | Not sampled |
| TLS echo | 7.00 / 9.00 / 3.00 | 7.19 / 7.19 / 2.13 | 341,667 / 128.16 | 348,833 / 177.34 |
| WS short echo | 4.53 / 6.38 / 2.69 | 3.91 / 3.91 / 2.94 | 49,421 / 43.44 | 23,447 / 64.56 |
| WS large echo | 8.28 / 11.50 / 4.94 | 4.00 / 4.00 / 3.00 | 212,578 / 30.25 | 202,639 / 98.84 |

On the moving prototype, Hyper H2 had 4.00 candidate pairs per stream
between the standard `clone_waker` and `drop_waker` vtables on non-main
threads, and 1.00 between `Spawner::spawn` and `Handle::detach`. The second
pair is consistent with the harness detaching spawned jobs, not proof that
one of those references can go. On fixed native H2, approximately 27.28 of
30.63 candidate pairs per request had neither site resolved in that build.
A fixed-core spawn did show 1.00 pair each round, also unresolved. The TSV
preserves its two return PCs rather than assigning it to an `Arc` source line.

No result qualifies for a limit: native H2 candidates ranged from 23.47 to
36.34 per request; the moving spawn pair slope ranged from −0.69 to 0.63.
The x86 copy control saw only one of three expected calls and refused (1),
so **no copy-byte readout came from this run**. The optimized macro's Linux
copy fault also passed when it should have failed (test exit 101). The C
control now forces an external function-pointer relocation, and the macro
control calls the wrapper directly. Those are different controls: one tests
GNU link redirection and the other tests budget enforcement. The repaired
[public-pair x86 job](https://github.com/mkusaka/ritsu/actions/runs/53286089049/job/165019772344)
passed both, plus normal-release erasure. The counterpart ARM64 job
`165019772517` hit the `atexit` link error in the copy probe, Arc probe,
and optimized macro test; none of those steps produced an ARM64 verdict.

## Public facade copy coverage

[Run 53286089049, x86 job 165019772344](https://github.com/mkusaka/ritsu/actions/runs/53286089049/job/165019772344):
three complete 32/64 copy slopes for each of 20 cells under stable 1.101.0.
Fixed `9807ea79`, moving `a105ab10`, same harness. Use medians per operation.
The call/byte columns count all wrapped `memcpy` and `memmove` activity,
including non-payload moves, before interpreting any one site. The coverage
column compares only the named worker-side boundary with the known payload;
it never divides all linked bytes by application bytes. A negative slope is
process noise, not a negative copy. No payload check means no verdict.

| Cell | Fixed `memcpy`, `memmove` calls/bytes | Moving `memcpy`, `memmove` calls/bytes | Payload coverage at the selected boundary, fixed / moving |
| --- | --- | --- | --- |
| Spawn | 0/0, 0/0 | 0/0, 0/−1.5 | No payload check |
| Wake | 0/0, 1/−1.5 | 0/0, 1/−3 | No payload check |
| H1 GET | 16/3,210, 5.13/3 | 15/1,930, 5/1.5 | No body; no verdict |
| H1 fixed upload | 30/63,405, 3.75/1.5 | 30/63,189, 4/−3 | `server_input::take` and collection: 32,770/32,770 bytes (100%) in both |
| H1 chunked upload | 59/63,729, 4.25/0 | 59/63,513, 6/0 | Same two stages: 32,770/32,770 (100%) in both |
| Hyper H2 | 69/12,556, 0/−3 | 67.06/12,254, 0/0 | No body; no verdict |
| Native H2 upload | 55.5/60,429, 13.88/16,367 | 53.94/59,586, 11.03/16,349 | `request_pages::read` and collection: 32,770/32,770 (100%) in both; other copies remain |
| TLS echo | 44.69/135,400, 9/81,942 | 46.91/134,613, 9/81,943 | Plaintext queue to server read buffer (`ChunkVecBuffer::read`): 16,384/16,385 (99.994%) in both |
| WebSocket short | 3/18, 1/0 | 3/18, 0.88/3 | `extend_masked` + reply encode: 8/8 (100%) in both |
| WebSocket large | 9.16/51,744, 0.69/−3 | 9.22/51,745, 0.81/1.5 | Reply encode 16,385/16,385; inbound `extend_masked` only 17/16,385 (0.10%) in both |

H1 and native H2 collection sites are the return PCs that each carry exactly
16,385 bytes per operation in the echo handler; the body extraction in H1 and
page read in H2 carry the other 16,385. For WS, the missing inbound bytes go
through the fused mask loop, not a linked payload copy. The TLS one-byte gap
is a coverage miss, not evidence of incorrect plaintext. These checks do not
cover other paths, libc internals or kernel copies, and are not a regression
threshold. Separately, native H2 moved about 16.3 KiB in the wire receive
window and 5.7–6.3 KiB at a handler future move per request. These are
attribution leads for the HTTP/2 upload lane, not proofs of avoidability.

The same x86 artifact has 60/60 complete Arc slopes and 60/60 plain slopes.
These medians are from the matched public facades, not the prototype-only
comparison above. Arc and plain counters come from different builds.

| Cell | Fixed add / drop / pair | Moving add / drop / pair | Fixed Ir / RMW | Moving Ir / RMW |
| --- | ---: | ---: | ---: | ---: |
| Spawn and join | 4.31 / 7.31 / 1.00 | 5.12 / 6.12 / −0.12 | 3,289 / 87.19 | 2,242 / 51.06 |
| Foreign wake | 2.97 / 3.94 / 0.38 | 3.66 / 3.66 / 0.59 | 1,408 / 41.94 | 1,742 / 46.00 |
| H1 GET | 7.31 / 8.84 / 3.31 | 5.75 / 5.75 / 3.00 | 27,413 / 20.94 | 31,926 / 83.69 |
| H1 fixed upload | 3.94 / 4.25 / 2.12 | 6.03 / 6.03 / 2.94 | 185,484 / 67.91 | 180,499 / 100.97 |
| H1 chunked upload | 4.09 / 4.78 / 2.09 | 12.31 / 12.31 / 5.12 | 206,272 / 67.69 | 204,204 / 100.47 |
| Hyper H2 | 22.84 / 29.28 / 8.16 | 21.06 / 22.06 / 9.06 | 71,014 / 238.31 | 70,051 / 184.66 |
| Native H2 upload | 76.59 / 95.22 / 31.69 | 60.38 / 64.38 / 23.59 | 287,250 / 562.94 | 286,342 / 510.09 |
| TLS echo | 7.00 / 9.00 / 2.97 | 7.03 / 7.03 / 2.03 | 356,696 / 133.16 | 376,197 / 132.38 |
| WS short echo | 8.28 / 11.44 / 5.03 | 2.47 / 2.47 / 1.44 | 46,997 / 37.16 | 38,867 / 63.59 |
| WS large echo | 5.81 / 8.12 / 3.41 | 1.28 / 1.28 / 0.72 | 206,370 / 22.81 | 191,234 / 61.12 |

## Native H2 Arc attribution

Run `--arcs --arc-stacks --core ritsu --operation h2-native` or select
`trial=arc-h2`. The disposable Rust library and its callers get unwind
tables. At each hook, match the original return PC in the unwinder and keep
two more physical frames for both halves of a pair. A missing frame is
unresolved; an inlined or tail-elided frame cannot be recovered by unwinding.
The trace keeps addresses and linked names, does not dereference allocation
identities, and is not the instruction-count build. The control distinguishes
calls through two additional frames.

### Handoff to the HTTP/2 upload lane

[Run 53287600834, x86 job 165024519008](https://github.com/mkusaka/ritsu/actions/runs/53287600834/job/165024519008),
`89b6703c`, same two-frame, 16,385-byte upload. Three 32/64 slopes gave
50.72–52.03 increments, 64.91–66.91 drops and 16.50–17.69 candidate pairs per
request. These are **not** the earlier 74/31 totals with better labels;
adding unwinding and the more expensive recorder changed the poll schedule.
Use this run to locate work, not subtract its totals from the first run.
Both endpoints and the immediate extra caller resolved on every candidate
pair in all three rounds. `arc-stacks.tsv` retains both extra frames on each side.
ARM64 job `165024518733` failed to link the probe (`atexit`), so this handoff
is x86-only.

| Source/physical caller | Increments/op | Representative matching pairs/op | Disposition |
| --- | ---: | ---: | --- |
| `ready::Next::poll` in `Driver::run`'s join select | 3.75 | 3.06 to `Next::drop` | Best wake lead. A discarded wait unregisters, so this is not three proven redundant clones; first check whether the join wait can survive unrelated driver turns. |
| `WaitCancelled::poll` under `ActiveHandler::cancelled` | 3.25 | 2.25 within the same poll symbol | Inspect the exact register/recheck sites for unnecessary replacement or a clone on the ready return. Do not remove sticky recheck or clone a foreign waker under the lock. |
| Readiness `Enrollment::poll` under socket `Attempt::poll` | 2.91 | 1.88 within `Enrollment::poll` | Compare repeated registration against actual socket progress; an outstanding readiness waiter still needs an owned observer. |
| `Acquire::poll_grant` under body `Endpoint::send_piece` | 2.00 | 1.00 within that grant poll | Distinguish reuse of an equivalent observer from a live grant or retry; a cancelled grant must still refund. |
| `Notify::notified` under the driver root | 3.94 | 1.50 to the driver polling closure | The owned future needs its handle across waits; a borrowed wait or fewer waits might save the short-lived traffic. |
| `Notify::notified` under `Endpoint::send_piece` | 1.12 | Not isolated | Same lifetime question on the body channel. Preserve driver/future ownership after publication. |
| `Command::piece` under `Endpoint::send_piece` | 3.00 | Not isolated | Each nonempty output command carries a budget charge. The tested response has headers and two data commands; do not drop those references unless charge ownership moves with the command. |
| `State::install` under the driver poll | 2.00 | Not isolated | Input pages carry charges until consumed: `request_pages::read` observed two drops. Treat these as two page lifetimes, not transient state clones. |
| `ConnectionHandlers::admit`, `share`; `Monitor::request`; `Mail::new` | 1.00 each | Not isolated | Once per request, not per DATA frame. The spawned handler can outlive the dispatch call; borrowing from an unrelated owner is not equivalent. |

The 3.72 same-family `Signal::transition` increments and drops through the
fixed executor are a separate scheduler lead; do not tune the retiring core
on the strength of this report. Leave all of these H2 source changes to the
upload lane.

## Paired interventions

`python3 perf/copy-sites.py --duplicate --plain` labels independent starts
of the same executable. `--trial h1-collect` and `--trial h2-collect` each
apply one [patch](../perf/copy-trials/) to a disposable HEAD archive while
measuring the unchanged working branch as the control. Select the same
`--trial` for the plain, copy and Arc modes, or use the workflow's `trial`
input. Neither HTTP patch is product code. Both trade a scratch-to-vector copy
for extending and zeroing the result before a read. The prediction is one
less payload copy per successful collected body; the refcount prediction is
no meaningful change. Extra writes or vector growth can erase the benefit.
Use the same-host plain instruction and RMW deltas to judge the 1% bar, not
the diagnostic probe's elapsed time. Patches apply to the intended single
files in the archive; no intervention performance result is available yet.

`--trial proto-borrow-waker` uses `futures-task` 0.3.34's `waker_ref` in the
archived prototype's `Task::run`, keeping the same `Wake` implementation for
both consuming and borrowed wakes. The owning `Arc` lives across the poll;
a consumer that clones the waker still gets an owning clone. This predicts
one fewer Arc increment/drop per successful poll, not necessarily one per
spawn or wake operation. Spawn and foreign-wake smoke passed on the patched
archive (0). No runtime dependency was added to the branch, and the trial
does not change the ownership of a runnable after queue publication.

The two intervention dispatches initially hit Actions HTTP 403. The already
queued [public-facade run](https://github.com/mkusaka/ritsu/actions/runs/53286089049)
later produced the [complete x86 copy readout](#public-facade-copy-coverage).

## Fixed-window trials

`trial=gate-h1-borrow-shutdown` uses the [costgate lane](https://github.com/mkusaka/ritsu/blob/e3da1d8125df037ea75bf113491922a29f5cfaed70c0b7da01c11bd04c64a76a/perf/costgate.py)'s
unchanged collector and scripted workload for both source archives. Compare
paired 16-operation instructions and RMWs on reused H1 with one field, ten
fields and a small body. The variant borrows the shutdown token and mutably
borrows the transport in the same poll; it does not change which branch wins.
It predicts one fewer strong increment/drop for each empty-buffer probe.
The scripted test passed after correcting a selector that had selected zero
tests. [Run 53287605376, x86 job 165024528998](https://github.com/mkusaka/ritsu/actions/runs/53287605376/job/165024528998)
measured exactly −160 instructions and −32 RMWs per 16 requests in all
18 pairs (three HTTP shapes, both owners, three rounds). That is −10
instructions and −2 RMWs per request: 0.043–0.055% and 3.68–4.72%,
respectively. No row raised the other counter. Leave it as an archive patch
for the HTTP owners; this is a CPU work count, not a
throughput or tail result. Do not adopt if one counter rises, the other saves
less than 1%, or the direction changes among checked windows. The gate's standard
`spawn` uses a local executor; it does not exercise the moving worker's
borrowed-waker variant. Likewise the scripted H1 body cell calls `read`,
not `read_to_end`, so it cannot price the prior collection patch.

`trial=gate-copy-trials` tests these patches independently against an
unchanged archive. [Run 53289393845, x86 job 165030136808](https://github.com/mkusaka/ritsu/actions/runs/53289393845/job/165030136808)
and [ARM64 job 165030136535](https://github.com/mkusaka/ritsu/actions/runs/53289393845/job/165030136535)
(`fc08d9b9`, configured x86 and GitHub-hosted ARM64) each completed 108
control/intervention pairs. Three rounds on both owners gave 18 pairs per
H1 patch (three shapes) and six for each WS or TLS patch (one shape). Negative
is less work; delta ranges are per 16-operation window. All ten passed the
scripted functional smoke first.

| Patch | One predicted removal | x86 Δ instructions / RMW | ARM64 Δ instructions / RMW | Decision |
| --- | --- | ---: | ---: | --- |
| `h1-borrow-shutdown` | Shutdown token clone/drop on empty head input | −160 / −32 | −461 to −325 / −42 to −11 | Handoff: at least 1.27% less RMW in all windows |
| `h1-borrow-monitor` | Owned request monitor guard | −64 / −32 | −516 to −404 / −45 to −17 | Handoff: at least 1.99% less RMW; H2 keeps its owned guard |
| `h1-inline-handler` | Box and move of the handler future | −10,674 to −10,466 / 0 | −10,716 to −10,614 / −14 to +10 | Hold: ARM64 RMW can rise, despite fewer instructions and one fewer allocation |
| `h1-direct-parsed-head` | Nested `Result` transfer for an already parsed head | −1,312 to −1,280 / 0 | −1,540 to −1,270 / −38 to +24 | Reject: instruction saving below 1%, RMW sometimes rises |
| `ws-short-unmask` | Staged tail copy on a masked four-byte input | −1,136 / 0 | −952 to −944 / −2 to 0 | Hold: 1.18–1.20% fewer ARM64 instructions, 0.35% on x86 |
| `ws-encode-four` | Slice-copy call for a four-byte unmasked reply | −384 to −288 / 0 | −388 to −376 / −1 to +2 | Reject: below 1%, RMW sometimes rises |
| `tls-cache-writer-waker` | A writer-waker clone/drop per busy poll | −608 / −96 | −2,108 to −1,974 / −113 to −83 | Candidate: 6.44–8.67% less RMW on ARM64, 7.45–7.47% on x86; price setup and retained state before adopting |
| `tls-inline-write-future` | Constructor move before boxing the write | 0 / 0 | −20 to +48 / −6 to +11 | Reject: no repeatable saving |
| `tls-keep-equivalent-waker` | Replacing an equivalent sender observer | +960 / +96 | +1,983 to +2,080 / +84 to +107 | Reject: second lock on a miss raises both |
| `tls-defer-header-copy` | Copy of an already complete five-byte header | 0 / 0 | −13 to +31 / −3 to +8 | Reject: no repeatable saving |

Inlining the H1 handler also removes one allocation of 1,048 requested
bytes per request. Short WS unmask saves four requested allocation bytes
per message, not four measured copy bytes in this trial. Other allocation
metrics, and all syscall counts, were unchanged. Product HTTP files remain
with their owners.

For the moving-core lanes burstgap and sleepfloor: the separate
[`proto-borrow-waker` patch](../perf/copy-trials/proto-borrow-waker.patch)
borrows the poll waker used by worker tasks, not the local-executor waker.
`trial=gate-proto-borrow-waker` runs that task state directly in a costgate
window: submit, arm join, self-wake on the first poll, finish on the second,
and take the checked result. [Run 53289896397, x86 job 165031728760](https://github.com/mkusaka/ritsu/actions/runs/53289896397/job/165031728760):
all three pairs went from 10,855 to 10,295 instructions (−5.16%) and 224 to
160 RMWs (−28.57%) per 16 tasks, with no change in allocations, bytes, or
syscalls. This saves 35 instructions and 4 RMWs per task, consistent with
one less increment and decrement in each of the two successful polls.
[Hosted ARM64 job 165031729019](https://github.com/mkusaka/ritsu/actions/runs/53289896397/job/165031729019)
repeated the direction in three pairs: −1,156 to −1,138 instructions and
−65 to −61 RMWs per window (at least 8.05% and 25.73%, respectively).
Worker queues, parking and foreign wakes are not measured. Keep the patch
for the moving-core owners to test there; no moving pair limit.

## Sites to triage, not a measured ranking

| Site | One-change screen |
| --- | --- |
| [H1 `Core::read_piece`](../crates/ritsu-http/src/server.rs), upload lane | Compare a known-length refill into the caller slice with the buffered path; keep already-buffered bytes and the next request intact. |
| [H1 `Exchange::read_to_end`](../crates/ritsu-http/src/server.rs), upload lane | `h1-collect` compares collecting directly into a sized output vector rather than a scratch piece; check short reads and cancellation before adopting anything. |
| [H2 page push/read](../crates/ritsu-http/src/h2/request_pages.rs), HTTP lane | Trial taking ownership of a complete data page instead of copying into the queue; count retention and keep flow-control refunds unchanged. |
| [H2 `RequestExchange::read_to_end`](../crates/ritsu-http/src/h2/api.rs), HTTP lane | `h2-collect` tries removing the scratch copy on multi-page requests first; the queued page-to-output-buffer copy is unchanged. |
| [TLS `Reading::ingest`](../crates/ritsu-tls/src/stream.rs) | Repeat the direct-socket receive control with copy-byte and syscall counts; record work limits and one-read progress separately. |
| [WebSocket `queue_checked`](../crates/ritsu-ws/src/session.rs) | Trial sending an owned server payload with a separate frame header, then verify partial writes and control-frame ordering. |
| [WebSocket decoder `payload`](../crates/ritsu-ws/src/frame.rs) | Trial loaning a complete binary receive window to the message, checking fragmented input and retained backing storage against the copy. |
| [Fixed core `Next::poll`](../crates/ritsu/src/runtime/ready.rs) | `ReadySet::join_next` already takes a ready key before it reaches `Next`. A second pre-clone check is interesting only in the race with publication after that initial miss; price its extra lock on the ordinary Pending path. |
| [Moving core `run_limited`](../crates/ritsu-core-proto/src/runtime.rs), core lane | Compare a per-poll scope handoff that does not increment and drop the same strong reference; require nested spawn and unwind coverage. |
| [Moving core `Header::schedule`](../crates/ritsu-core-proto/src/runtime.rs), core lane | Count the temporary home reference first; remove it only in a trial with an independently held owner across publication and concurrent task retirement. |
| [Moving core `Task::run`](../crates/ritsu-core-proto/src/task.rs), core lane | `proto-borrow-waker` tests eliminating the poll's owned waker; keep escaped clones and check wake and protocol costs before drawing a verdict. |

The copy readout, H2 caller handoff and cross-architecture trial verdicts
are above. No trial changed product code. CI limits remain open.
