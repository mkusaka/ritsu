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
on the public runtime. The latter still needs a separate build of the
moving public facade: a prototype socket alone does not move the driver
and handler tasks off the public spawner.

The diagnostic executable links `--wrap=memcpy` and `--wrap=memmove`, so it
counts calls to those symbols resolved by the executable's linker, including
compiler-generated calls. It does not see inlined byte copies, compiler
helpers with other names or private copies within libraries. Third argument
bytes are requested bytes, not hardware traffic. A known return address is
credited to a function only if it follows a direct call to that wrapper in
this image. Other rows (including tail transfers) stay unresolved. `main`
includes the peer and coordinator; `other` includes workers and helpers.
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
fixture passed (0). macOS explicitly calls the shim in the control; it does
not validate Linux linking, nor have the real workloads been measured.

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
libtest traffic included. No Ritsu operation was measured with this mode.
The diagnostic sysroot and C hook are not dependencies of a normal release.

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
one copy-byte budget failure, one balanced clone/drop, and an unwind. macOS
calls the copy shim explicitly; only Linux checks linker interception. `miri`
runs the Rust budget decision without foreign hooks. The normal release
fixture had identical `nm` and `objdump` listings with the guard feature off
and with the feature on but the test target disabled (exit 0). No runtime
unsafe site changed. This is not a guarantee about builds that deliberately
link the test shim.

The [costgate ledger](https://github.com/mkusaka/ritsu/blob/d11434cbfe7fcdf7071d1a6fc50ada0d95054b15f3a6da3334cb3cb4819a5e6c/docs/zero-cost-checks.md#fixed-window-operation-costs)
qualifies per-window limits with separate runner boots and held-out controls.
Its `bytes` unit means allocator-requested bytes, not linked copy bytes;
`rmw` is not an Arc counter. Extend that ledger only after the new counters
qualify on a deterministic workload. Do not set a zero limit from a missing
probe or a limit from these planted fixtures.

## Paired interventions

`python3 perf/copy-sites.py --duplicate --plain` labels independent starts
of the same executable. `--trial h1-collect` and `--trial h2-collect` each
apply one [patch](../perf/copy-trials/) to a disposable HEAD archive while
measuring the unchanged working branch as the control. Select the same
`--trial` for the plain, copy and Arc modes, or use the workflow's `trial`
input. Neither patch is product code. Both trade a scratch-to-vector copy
for extending and zeroing the result before a read. The prediction is one
less payload copy per successful collected body; the refcount prediction is
no meaningful change. Extra writes or vector growth can erase the benefit.
Use the same-host plain instruction and RMW deltas to judge the 1% bar, not
the diagnostic probe's elapsed time. Patches apply to the intended single
file in the archive; no performance result is available yet.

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

These interventions were not run. The release bytes, reference-count rates,
instruction deltas, rankings and adoption verdicts are open.
