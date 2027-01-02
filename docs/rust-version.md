# Rust version

Ritsu supports **Rust 1.95 or newer**. The simulator's [operation ID allocator](../crates/ritsu/src/sim/completion.rs)
uses [`AtomicU64::try_update`](https://doc.rust-lang.org/std/sync/atomic/struct.AtomicU64.html#method.try_update),
stable since 1.95, so it can reject overflow without issuing a duplicate ID.
A newer compiler may produce different code from the same source; users do
not have to wait for a minimum version increase to use it. Prefer the latest
patched stable toolchain when available.

Raise the minimum only in a minor release, never a patch, with a migration
note naming the first affected Ritsu release, the new Rust version, and how
to upgrade or stay on the last compatible release. Update package metadata
and the [minimum Rust CI job](ci.md) together. Proofs, models, fuzzing and
performance tooling use their own pinned toolchains. A floor change must not
make any production proof use a different body from the one that ships.

## Screen fixed before dispatch

A compiler upgrade can change code generation and the standard library without
changing our source. Compare unchanged Ritsu with the official Rust 1.95.0 and
1.101.0 toolchains first. Then compare each independent source trial with the
unchanged 1.101.0 build. Neither a compiler-only saving nor a shorter spelling
justifies excluding older compilers.

Use the checked `cost-work` driver and its locked graph on GitHub's Ubuntu
24.04 x86-64 and ARM64 runners. Count Callgrind user instructions on a normal
release build, allocation and reallocation calls on a separate instrumented
build, and report stripped ELF bytes and `.text` for the same whole driver.
For each of three paired rounds run 300 and 600 operations in fresh processes;
report `(600-count - 300-count) / 300`. The second round reverses the build
order. A second label for the identical 1.101.0 executable checks repeatability.
Keep channel turns, timer register/cancel and remote spawn/join as controls;
check both a mix of authorities in isolation and actual persistent HTTP/1
requests. The driver checks outcomes before reporting counts. More or fewer
kernel calls and changes in atomic latency are outside Callgrind's measure.

- Slice splitting prediction: one delimiter scan with fewer index/bounds
  operations will cut isolated authority instructions by at least 2%; the
  gain may vanish in full requests.
- Per-function size optimization prediction: the HTTP/1 server poll's
  error-handling and coroutine code will take less `.text`, but more calls
  may increase executed instructions. This is a size test, not a speed claim.
- A speed-based floor raise needs at least 1% fewer instructions per complete
  operation on both architectures, or a repeatable allocation saved per
  operation, without a repeatable regression over 1% in another valid cell.
  In either case the observed change must exceed the identical-binary spread
  on each host. An isolated win does not qualify. Independently, removing
  an unsafe obligation or simplifying a real proof can qualify if checks
  remain valid and counts do not regress. A correctness or proof failure
  rejects a candidate. If duplicates straddle the threshold, or a tool does
  not produce valid counts, report the cell as inconclusive; do not impute it.
  Do not time a candidate that does not survive these screens.

Reproduce with [Function cost map](../.github/workflows/cost-map.yml) in
Rust version mode (the base and each trial are full commit IDs), or with
`bash perf/msrv-counts.sh BASE TRIAL...` on Linux with the same toolchains,
Valgrind and binutils. No timing runs are needed on the development Mac.

## What a source change could buy

Reviewed the official release notes for every minor after 1.95 through stable
1.101. These are opportunities, not measured improvements.

| Release | Ritsu site and disposition |
| --- | --- |
| [1.96](https://github.com/rust-lang/rust/blob/1.96.0/RELEASES.md#version-1960-2026-05-28) | `Pin` unsizing rejects invalid coercions; the [present executor](../crates/ritsu/src/executor.rs) already pins boxed futures and the root poll explicitly. `NonZero` ranges and the new `core::range` spelling do not change how the [vacancy queue](../crates/ritsu/src/runtime/vacancy.rs) takes the first B-tree entry. `AssertUnwindSafe::from` is equivalent to its tuple constructor. |
| [1.97](https://github.com/rust-lang/rust/blob/1.97.0/RELEASES.md#version-1970-2026-07-09) | `lowest_one` gives a bit index, but the scheduler [already checks nonzero and uses `trailing_zeros`](../crates/ritsu/src/runtime.rs); `isolate_lowest_one` does not supply the index or clear the bit. The atomic alignment `cfg` does not discharge memory-ordering obligations. The five named target features are for LoongArch, not ARM64 or x86-64. The `pin!` fix does not replace the moving core's [`Pin::new_unchecked`](../crates/ritsu-core-proto/src/task.rs), which polls in a shared allocation. |
| [1.98](https://github.com/rust-lang/rust/blob/1.98.0/RELEASES.md#version-1980-2026-08-20) | `Atomic*::from_mut` and the slice conversions need exclusive borrows, not the [shared peer bitmap](../crates/ritsu/src/runtime.rs). `NumBuffer` can format HTTP/1 nonzero lengths without heap scratch, but [the current formatter](../crates/ritsu-http-proto/src/framing.rs) already uses stack scratch and shares its decimal/hex code with [Verus](../crates/ritsu-http-proto/proofs/framing.rs). The experimental H2 [header encoder](../crates/ritsu-http/src/h2/mail.rs) still needs an owned vector per field; avoiding that allocation needs a different encoder contract. Cached [Date](../crates/ritsu-http-proto/src/date.rs) formatting runs once per thread per second. `subslice_range` finds offsets the [line scanner](../crates/ritsu-http-proto/src/scan.rs) already has. `strip_circumfix` does not replace [ETag parsing](../crates/ritsu-http-proto/src/headers.rs), which finds a closing quote before inspecting the list suffix. Derived `PartialOrd` and Windows thread-local changes affect unchanged source. |
| [1.99](https://github.com/rust-lang/rust/blob/1.99.0/RELEASES.md#version-1990-2026-10-01) | `VecDeque::retain_back` changes visitation order, not allocation, in the [completed-child queue](../crates/ritsu/src/future/set.rs). The Box and Vec parts APIs do not help when [remote submission](../crates/ritsu/src/runtime.rs) constructs a typed Box directly and the [I/O pool](../crates/ritsu/src/io/buffers.rs) retains the original Vec. The new `UnsafeCell` guarantee still needs exclusivity in the [moving task cell](../crates/ritsu-core-proto/src/task/cell.rs). Inclusive range iteration and LLVM 23 benefit unchanged source; x86 vector-register `i128` inline assembly has no matching site. |
| [1.100](https://github.com/rust-lang/rust/blob/1.100.0/RELEASES.md#version-11000-2026-11-12) | `Allocator`, Box reuse (`take`, `map`) and `Vec::from_fn` do not eliminate an allocation in [task submission](../crates/ritsu/src/runtime.rs) or the [aligned buffer pool](../crates/ritsu/src/io/buffers.rs) without a separate layout/lifetime change; a custom allocator adds an unsafe contract. `UnsafeCell::as_mut_unchecked` renames the access but cannot replace the exclusivity proof or Loom shim for the [task cell](../crates/ritsu-core-proto/src/task/cell.rs). `DropGuard` does not replace the [reservation destructor](../crates/ritsu/src/runtime.rs) whose return also publishes capacity. `trim_prefix` and `trim_suffix` would hide a missing prefix in the [version parser](../crates/ritsu-http-proto/src/parse.rs). Sample PGO is a build option, not a source floor. |
| [1.101](https://github.com/rust-lang/rust/blob/1.101.0/RELEASES.md#version-11010-2026-12-24) | Trials: `slice::split_once` in [authority validation](../crates/ritsu-http-proto/src/parse.rs) and `#[optimize(size)]` on the [HTTP/1 connection poll](../crates/ritsu-http/src/server.rs). Ordinary async inline hints now also affect the generated poll without a new source requirement. `RawWakerVTable` alignment does not change the [Arc-backed waker code](../crates/ritsu/src/executor.rs) or ordering. No new safe pin projection or `MaybeUninit` shortcut removes [macOS kqueue code](../crates/ritsu/src/io/kqueue.rs): rustix returns the initialized slice; the unsafe call is about registration. `SyncView` requires a mutable borrow to reach non-`Sync` data; the [task cell](../crates/ritsu-core-proto/src/task/cell.rs) reaches it through a shared allocation after an atomic claim. `try_cast_aligned` and `cast_slice` neither initialize anything nor replace the [pool's offset calculation](../crates/ritsu/src/io/buffers.rs). Equal-capacity `Vec::into_boxed_slice` is a guarantee for unchanged calls; `Vec::try_remove` and const collection `len` do not replace [arena key validation](../crates/verus-memory/src/arena_lookup.rs) or the [timer tree](../crates/ritsu/src/time.rs). |

For the H2 formatting opportunity, the unsigned specialization in
[Rust 1.101's `ToString`](https://github.com/rust-lang/rust/blob/1.101.0/library/alloc/src/string.rs)
uses a stack buffer before copying the digits into a `String`, and
`String::into_bytes` keeps that allocation. Moving to `NumBuffer` and
`to_vec` cannot save an allocation here.

The new combination of `#[inline(always)]` and `#[target_feature]` helps only
when the caller can run the feature. Neither ARM64 LSE nor x86-64 BMI first
became available in 1.101. [Unconditional LSE](performance-guide.md#what-not-to-repeat-unchanged)
improved a moving-core candidate but dropped CPU compatibility and still
missed the CPU limit. Neither the [peer bitmap](../crates/ritsu/src/runtime.rs)
nor [moving task wakes](../crates/ritsu-core-proto/src/task.rs) needs a new
ordering or dispatch branch to use a newly spellable attribute. There is no
new cold hint in this range other than the optimization attribute; the
[vacancy retry](../crates/ritsu/src/runtime/vacancy.rs) is already marked cold.

## Results

[Run 53270926783](https://github.com/mkusaka/ritsu/actions/runs/53270926783)
passed both four-vCPU jobs (AMD EPYC 9V45 and Neoverse V3, Valgrind 3.22.0).
The artifacts hold per-process counts, host data, compiler revisions and
stripped executable hashes. The unchanged source was `f6616f83`; both
source trials used 1.101.0 with the same harness and lockfile. The
[first](https://github.com/mkusaka/ritsu/actions/runs/53268370090) and
[second](https://github.com/mkusaka/ritsu/actions/runs/53269138919) dispatches
rejected full SHA-256 IDs before measuring. The corrected run used resolvable
prefixes; dispatch validation now also accepts full SHA-256 IDs. The script
uses extraction times so Cargo cannot silently reuse a previous trial's
objects when switching archived sources in the same directory.

### Compiler only: Rust 1.95.0 to 1.101.0

Callgrind user instructions per checked operation: medians by compiler,
followed by median paired change and its min–max range. The paired change is
computed within each round, not from the two medians.

| Operation | x86-64 1.95 → 1.101 | Paired change | ARM64 1.95 → 1.101 | Paired change |
| --- | ---: | ---: | ---: | ---: |
| Channel turn | 279 → 285 | +2.28% [−5.29, +10.15] | 283 → 294 | +5.38% [+3.37, +6.13] |
| Timer register/cancel | 868 → 858 | −1.18% [−1.48, −0.40] | 898 → 896 | −0.07% [−0.50, +0.26] |
| Remote spawn/join | 3,280 → 3,289 | +0.68% [−0.31, +0.88] | 3,754 → 4,046 | +7.77% [+7.76, +7.84] |
| Authority mix | 383 → 398 | +3.94% [+3.87, +8.64] | 326 → 322 | −0.30% [−1.21, +0.42] |
| HTTP/1 reply | 35,125 → 38,093 | +8.53% [+6.75, +12.67] | 17,501 → 16,411 | −6.23% [−30.75, +21.41] |

The duplicate-binary HTTP/1 changes span −1.22% to +32.70% on x86-64
and −21.78% to +27.92% on ARM64. Both compiler comparisons for that cell
are inconclusive, as are x86-64 channel and spawn/join and ARM64 authority
and timer. In contrast, the ARM64 spawn/join increase is well outside the
identical-binary range (0% to +0.27%). These are instruction counts, not
latency or proof of a compiler regression in every workload.

Allocations and reallocations per operation did not change systematically
for either compiler or source trial. Spawn/join used 3/0 and the full HTTP/1
harness 5/1; the channel, timer and authority medians were 0/0. One ARM64
1.95 timer pair had four extra allocations at the larger count. The whole
stripped driver (which also links the comparison runtimes), in bytes:

| Host | Stripped 1.95 → 1.101 | `.text` 1.95 → 1.101 |
| --- | ---: | ---: |
| x86-64 | 3,714,216 → 3,680,072 | 2,609,928 → 2,599,752 |
| ARM64 | 3,551,160 → 3,551,256 | 2,467,492 → 2,465,036 |

### Source trials on Rust 1.101.0

Each trial is against unchanged 1.101.0, not against 1.95.0. Sizes are
candidate minus control. HTTP/1 numbers are inconclusive on both hosts:
for either candidate the range overlaps the identical-binary spread.

| Trial | Authority Ir, x86-64 / ARM64 | HTTP/1 Ir, x86-64 / ARM64 | Stripped bytes, x86-64 / ARM64 | `.text` bytes, x86-64 / ARM64 |
| --- | --- | --- | ---: | ---: |
| [Slice `split_once`](https://github.com/mkusaka/ritsu/commit/61f060cb505832c772821bca6603aad510ad73fde34db1dc1f558ae1fd1c58ac) | −2.43% [−5.70, −1.73] / +0.31% [−0.46, +0.85] | +18.19% [−4.76, +21.33] / +7.46% [−29.08, +27.79] | +112 / 0 | +96 / −4,012 |
| [`#[optimize(size)]`](https://github.com/mkusaka/ritsu/commit/e729601db823ac81e827c50b601caabd90d6fae0bb24ca0593ce85c597260381) | −1.41% [−2.28, −0.46] / −1.01% [−1.37, −0.06] | +18.03% [−8.38, +23.30] / +3.44% [−25.71, +39.67] | −352 / 0 | +880 / +8,348 |

The isolated slice-split saving on x86-64 did not carry over to ARM64 or
establish a whole-request saving. HTTP/1 uses one local, persistent client
with `Host: localhost`; the isolated mix includes ports and bracketed
addresses. The size attribute did not even reduce the linked `.text` size
on either host. Neither trial removed unsafe code, simplified a proof or
saved an allocation. No candidate qualified for timing or a higher floor.
Retain both current implementations. To revisit a whole-request effect, first
get a repeatable HTTP/1 instruction cell with an identical-binary control.

## Spawn/join attribution plan

Rebuild the original `f6616f83` source and locked graph on every official
minor release from 1.95.0 to 1.101.0. Run only the checked remote spawn/join
workload, on the present and moving (`proto-lazy`) cores, on Linux ARM64 and
x86-64. Keep the N/2N slope and identical 1.101.0 duplicate. Subtract self
instructions by function within a host; do not add inclusive costs. A symbol
that moved across an inline boundary is not evidence of extra work on its own.
Keep the linked disassembly and executed atomic and fence counts to check
branch layout, duplicated work or transfers to helpers. An LLVM version,
standard library, or compiler policy change that merely coincides with the
jump is not attribution.

The first intervention removes just the benchmark's `#[inline(never)]` on
`spawn_join` at both endpoints. Rust 1.101 extends that hint to async `poll`;
see the [compiler change](https://github.com/rust-lang/rust/pull/149245).
If that is the main cause, the version jump should shrink without changing
allocations or production source, and the generated poll's call edges should
explain the difference. If the cost is elsewhere, keep the old benchmark for
source comparisons; use roll-forward and undo on the same compilers to test
a small fix. Accept a production change only if it recovers the roughly 292
ARM64 instructions on 1.101 within duplicate spread, has no loss beyond that
spread on 1.95 or x86-64, and retains races, ownership, checked results and
allocation counts. Hand off moving-core changes rather than editing them here.
Leave the noisy HTTP/1 cell to the deterministic-driver work.

Dispatch [Function cost map](../.github/workflows/cost-map.yml) with
`msrv_spawn=true` and `base` set to the original source commit. Any additional
trial commits run separately on both endpoint compilers.

## Spawn/join attribution

[Run 53279049296](https://github.com/mkusaka/ritsu/actions/runs/53279049296)
passed both hosted jobs (Neoverse N2 and AMD EPYC 9V45, Valgrind 3.22.0)
on the original source. Median user instructions per checked remote
spawn/join, from three N/2N rounds:

| Rust | ARM64 present | ARM64 moving | x86-64 present | x86-64 moving |
| --- | ---: | ---: | ---: | ---: |
| 1.95.0 | 3,737 | 2,599 | 3,300 | 2,320 |
| 1.96.0 | 3,725 | 2,567 | 3,295 | 2,303 |
| 1.97.0 | 3,648 | 2,575 | 3,189 | 2,288 |
| 1.98.0 | 3,653 | 2,576 | 3,249 | 2,285 |
| 1.99.0 | 3,675 | 2,559 | 3,254 | 2,271 |
| 1.100.0 | 3,713 | 2,546 | 3,255 | 2,270 |
| 1.101.0 | 4,044 | 2,779 | 3,291 | 2,254 |
| 1.101.0 duplicate | 4,035 | 2,752 | 3,289 | 2,253 |

The ARM64 jump is between 1.100.0 and 1.101.0 in both cores. The present
core still takes three allocations per operation, and the moving core one.
The median per-symbol deltas for the three biggest helpers account for
254 extra instructions on the present core and 129 on the moving core:

| ARM64 helper | Present extra Ir/op | Moving extra Ir/op |
| --- | ---: | ---: |
| `__aarch64_cas4_acq` | 126.02 | 62.95 |
| `__aarch64_swp4_rel` | 75.55 | 38.19 |
| `__aarch64_ldadd8_rel` | 52.43 | 28.08 |

Across all `__aarch64_*` helpers, sums of per-symbol medians rose from 443
to 781 on the present core and 251 to 458 on the moving core; executed
atomic instructions in those functions stayed near 84 and 50 respectively.
This is more work per atomic, not a jump in the number of atomics. The
`cas4_acq` and `swp4_rel` callers include the inbox, executor queue and join
result mutexes; `ldadd8_rel` and `ldadd8_relax` include reference counts.
For the moving-core lane, the same helpers are reached from worker sleep and
run paths and the shared task join and reference-count paths. There is no
moving-core source change here.

Removing the benchmark's async inline hint recovered only about 74 ARM64
instructions in the present core and 14 in the moving core on 1.101.0. In the
present core the out-of-line `Handle::poll` gained 176 and the formerly
inlined `spawn_join` closure lost 131 self instructions at the release edge;
that shift is not the dominant cost. LLVM 23 first arrived in 1.99, with no
comparable jump. Rust 1.101 [switched from the C shims to its Rust outlined
atomics even in C-enabled builds](https://github.com/rust-lang/rust/commit/22c6b7351dcd92cefbd5c8dacd5ddf2db762665f).
The Rust helper's disassembly has both paths: for example `cas4_acq` takes
five instructions with the LSE flag set, and ten on an uncontended successful
load-exclusive/store-exclusive path with it clear. The released ARM64 GNU
standard library's configuration only [installs the Rust initializer when
C builtins are disabled](https://github.com/rust-lang/rust/blob/1.101.0/library/std/src/sys/configure_builtins.rs).
The linked 1.100.0 program has `init_have_lse_atomics`, which writes the
same flag its atomics query after reading `AT_HWCAP`; the 1.101.0 program
has neither that constructor nor the Rust LSE initializer. Both linked
helpers contain the five-instruction LSE path. In [run 53282617657](https://github.com/mkusaka/ritsu/actions/runs/53282617657)
(`msrv_lse=true`), a CPU-checked call to the private initializer changed
1.101.0 ARM64 spawn/join from 4,055 to 3,716 instructions on the present
core and from 2,749 to 2,549 on the moving core (medians). The 1.95.0 ARM64
and cfg-out x86-64 controls showed no comparable change; neither is an
exact equality guarantee. The standalone GNU CAS loop in that run took
19.00 versus 24.01 instructions per iteration on 1.100.0 versus 1.101.0.
This confirms the long path in that measured GNU build; do not ship a
private-symbol dependency or change either task core to compensate.

### Minimal atomic reproducer

On a real Linux ARM64 host with LSE, save this as `atomic-repro.rs`.
Build with `rustc +1.100.0 -O atomic-repro.rs -o old` and
`rustc +1.101.0 -O atomic-repro.rs -o new`. Run each with `1000000`;
stdout is elapsed nanoseconds, excluding startup. The feature assertion
checks CPU support, not the dispatch mode. The native matrix adds the
`--lse-receipt` entry point to the same source to check what executes.
No Ritsu or custom assembly is needed for the timer.

<!-- msrv-atomic-repro -->
```rust
use std::{hint::black_box, sync::atomic::{AtomicU64, Ordering::Relaxed}, time::Instant};

fn main() {
    assert!(std::arch::is_aarch64_feature_detected!("lse"));
    let n: u64 = std::env::args().nth(1).unwrap().parse().unwrap();
    let counter = AtomicU64::new(0);
    let shared = black_box(&counter);
    let start = Instant::now();
    for _ in 0..n {
        shared.fetch_add(1, Relaxed);
    }
    let elapsed = start.elapsed();
    assert_eq!(shared.load(Relaxed), n);
    println!("{}", elapsed.as_nanos());
}
```

### Scope, supported builds, and the CI receipt

The public Rust tracker already has [#166418](https://github.com/rust-lang/rust/issues/166418).
Rust [#167317](https://github.com/rust-lang/rust/pull/167317) removes the
`compiler-builtins-c` exclusion from `std`'s initializer. The current
[beta source](https://github.com/rust-lang/rust/blob/beta/library/std/src/sys/configure_builtins.rs)
and [development source](https://github.com/rust-lang/rust/blob/main/library/std/src/sys/configure_builtins.rs)
have that change, and the distributed binaries below confirm it in the
successful default-link cells. This is not a blanket ARM64 regression: it
depends on the target and linked initialization path, and non-LSE CPUs are
expected to use the fallback.

**ARM64 server users:** On Rust 1.101.0, some Linux ARM64 builds can run
outlined atomics on the slower fallback even on an LSE-capable CPU; see
[Rust #166418](https://github.com/rust-lang/rust/issues/166418). Prefer a
fixed stable toolchain when available, or, if every deployment host has LSE,
build a separate executable with `RUSTFLAGS='-C target-feature=+lse'`;
that targets rebuilt crates, not precompiled std. Keep a portable binary
for older or unknown hosts.

`-C target-feature=-outline-atomics` without LSE makes freshly
compiled code use inline load/store-exclusive loops: it drops the call and
runtime test but gives up LSE even on capable hosts. Neither flag repairs
an already linked standard-library helper. Linker order cannot be assumed
to restore a constructor that `std` did not compile. A Rust toolchain with
the initializer fix is the portable route; do not replace the runtime's
ordering or call private symbols in shipped code.

[The native ARM64 workflow](../.github/workflows/cost-map.yml) (`arm_lse=true`)
records exact 1.100.0, 1.101.0, beta and nightly builds, GNU and musl, and
default, bfd, lld and mold. Against release, vary debug, LTO, 1/16 codegen
units, panic abort, static/shared C runtime, shared Rust std and the two
target-feature options one at a time; this is not a full factorial of the
profile switches. Explicit musl linkers use the host musl toolchain, unlike
the stock musl linker; unsupported link cells remain failures with logs.
Record the linked constructor, the actual dispatch byte after startup, and
three native timings. Compare portable and `+lse` spawn/join, echo bursts
of eight checked replies, and cross-thread waker notification in the present
core, the moving core and Tokio, with 1.100.0 and 1.101.0. Expect a shorter
loop only if the running helper uses LSE or the operation is inlined as
LSE; do not turn a constructor's presence, CPU HWCAP, or a compiler flag
into an observed mode. Keep raw within-arm timings even when a cross-arm
comparison is refused. These native timings are separate from the earlier
Callgrind instruction sweep.

The first [receipt](../perf/lse-receipt.py) resolved helper names and did not
follow the hot call; matching historical `on` receipts are not proof of
matched execution. The replacement traces actual `fetch_add`, CAS and swap
call sites in a `--lse-receipt` invocation of the measurement binary. It
reads the byte the reached helper loads, checks the taken branch, and
requires the three probes to agree. Inline LSE and inline LL/SC have
separate values; an unrecognized, mixed or failed probe returns `unknown`
and cannot qualify a pair. It measures these three linked call sites, not
every helper in every loaded object. In [the five native controls](https://github.com/mkusaka/ritsu/actions/runs/53298271471)
on Neoverse N2, it read `on` for 1.100.0 default (4.170 ns/atomic), `off`
for 1.101.0 default (4.764 ns), `on` for 1.101.0 static CRT (4.204 ns) and
mold (4.174 ns), and `inline-lse` for 1.101.0 `+lse` (3.991 ns). Repeat
with `arm_lse_controls=true`; do not reuse the old name-based receipts.

### Native matrix results

[Run 53287610908](https://github.com/mkusaka/ritsu/actions/runs/53287610908)
used one four-vCPU Neoverse-N2 host per job. Each successful minimal-program
cell is three runs of one million uncontended relaxed `fetch_add` operations.
These are loop nanoseconds per operation, not a standalone instruction latency.

| Rust 1.101.0 target / linker | What the tested profiles showed |
| --- | --- |
| GNU: default, bfd 2.42, lld | No constructor in debug, release, fat LTO, CGU 1/16, panic abort, dynamic CRT or shared Rust std; `+lse` and `-outline-atomics` did not restore a constructor either. Static CRT retained `init_have_lse_atomics`. The probe reported `on` throughout, but timings separate the affected and constructor-bearing builds; do not read those `on` receipts as proof of the loop's path. |
| GNU: mold 2.30.0 | All eleven cells retained `init_have_lse_atomics` and reported `on`. This is an observed escape in this link recipe, not a portable linker-order workaround. |
| musl: default linker | No constructor; `off` in debug, release, fat LTO, CGU 1/16, panic abort, static CRT, `+lse`, and `-outline-atomics` (the last two change the loop's lowering, not the residual helpers). Dynamic CRT reported `on` but timed like the slow loop; shared Rust std had no usable receipt. |
| musl: explicit bfd, lld, mold | All 132 builds across the four toolchains failed with the external musl toolchain; representative release failures lacked `libunwind`. No dispatch verdict for these cells. |

Rust 1.100.0 had its C initializer and `on` throughout the successful
GNU and default-musl cells. Distributed **1.102.0-beta.3 (`1b0df7e23`)** and
**1.103.0-nightly (`8fa4b7bfc`)** contain `RUST_LSE_INIT` and reported
`on` in all 44 GNU cells each and all ten observable default-musl cells
(shared Rust std remained unknown there). Thus the distributed default
GNU and musl builds tested did recover; neither beta nor nightly is a
qualification toolchain.

| Release build and mode | GNU ns/atomic | musl ns/atomic |
| --- | ---: | ---: |
| 1.100.0, default, outlined LSE | 4.18 | 4.18 |
| 1.101.0, default, slow-loop cluster | 4.81 | 4.75 (`off`) |
| 1.101.0, static CRT, default linker | 4.18 | 4.77 (`off`) |
| 1.101.0, mold | 4.21 | not linked |
| 1.101.0, default linker, `+lse` loop | 3.97 | 3.98 |
| 1.101.0, default linker, `-outline-atomics` loop | 4.78 | 4.78 |
| Beta / nightly, default, outlined LSE | 4.09 / 4.15 | 4.15 / 4.19 |

GNU default/bfd/lld 1.101.0 release medians were 4.78–4.81 ns; all three
static-CRT builds were 4.18–4.19 ns. The same loop at 4.75 ns on musl had a
directly observed `off` byte; GNU's 4.81 ns with no constructor and a raw
`on` receipt is inconsistent with the GNU 4.18 ns fast-path control. The
prior guarded GNU run isolates the helper effect for its own linker
recipe, but does not identify the byte used by each native GNU call site.
The observed outlined fast and slow clusters differ by about 0.6 ns per
operation (14–15%) on these N2 hosts, not a per-call price for paced echo.

### Native runtime timings

Same run, separate N2 host. Median of three paired N/2N process elapsed-time
slopes (1,000 and 2,000 iterations; eight replies per echo burst), in
µs per spawn/join, reply, or cross-thread waker notification. Each process
checks its work; the subtraction removes fixed setup approximately. This is
neither server CPU/reply nor a latency percentile. The four raw GNU receipts
said `on`, so the guard accepted both version pairs; the minimal GNU cells
above show why these timings cannot certify which helper path was hot.
`+lse` covers rebuilt crates only, not a rebuild of std.

| Operation | Runtime | 1.100 portable | 1.101 portable | 1.100 `+lse` | 1.101 `+lse` |
| --- | --- | ---: | ---: | ---: | ---: |
| Spawn/join | Present | 15.93 | 17.02 | 16.07 | 16.53 |
| | Moving | 15.59 | 16.47 | 15.95 | 15.54 |
| | Tokio | 19.32 | 19.45 | 19.65 | 19.44 |
| Echo burst | Present | 8.17 | 6.27 | 7.36 | 7.63 |
| | Moving | 8.77 | 8.09 | 8.46 | 8.30 |
| | Tokio | 7.59 | 7.77 | 8.13 | 8.18 |
| Notify | Present | 14.72 | 15.53 | 15.46 | 15.60 |
| | Moving | 15.26 | 15.89 | 15.68 | 15.85 |
| | Tokio | 18.93 | 19.75 | 19.62 | 18.51 |

**Gap:** No defensible fraction of the burst lane's 1.044× *server CPU*
gap is explained by this matrix: the 1.101.0 smoke timer's median paired
moving/Tokio ratio went 1.041→1.029 with `+lse` but the per-round shifts
ranged from −3.88 to +7.66 percentage points, and the earlier symmetric
rebuilt-std CPU control still missed 1.03 (1.047→1.060).

**Qualification:** Pin both ARM64 arms to the same portable GNU build of
official stable Rust and verify the actual called helpers have equal mode;
use 1.100.0 as the known-good stable pin while 1.101.0's GNU evidence
conflicts. Report a confirming run on the then-current official stable
beside the pinned verdict; see the [swap rules](task-core-swap-checks.md).
Symmetric `+lse` remains diagnostic, and no limit changes.

### Which burst runs to revisit

The [burst lane's record](https://github.com/mkusaka/ritsu/blob/46a7227d156c8ed809c30f3f59386b8b72a2ce9e4a2f9d23ac868916967c4b/docs/tokio-burst-gap.md#equal-arm64-targeting)
describes the original 53246932689 portable and candidate-only `+lse` arms,
the 53254013309/53256567814 portable, rebuilt-generic and rebuilt-LSE arms,
and the later portable pilots. For the generic official-1.101.0 GNU binaries,
outlined calls are expected to take the long path; no old burst receipt
measured the running byte. In 53246932689, `+lse` applied only to the candidate
crate, so its remaining outlined calls (including from std) and portable
Tokio were not a matched all-LSE pair. Rebuilt std is a different artifact:
do not assign its generic arm the official-binary flag without inspecting it.
The rebuilt `+lse` arms had zero outlined helper calls in the reported
binaries and do not use the long outlined path. Treat the other portable
CPU comparisons (including 53260469556) as likely affected, not independently
verified. RMW attempt counts such as 53270741288 still count the named
operations; they do not measure native cycles or confirm an LSE dispatch mode.

## Who can build with distribution packages

Package listings checked 2027-01-02 (x86-64 where relevant). This compares
compiler availability, not distro builds or system TLS support.

| Distribution | Package | Meets 1.95? |
| --- | --- | --- |
| Debian 13 (Trixie, stable) | [Default `rustc` 1.85.1](https://packages.debian.org/trixie/rustc); [Trixie backports 1.99.1](https://packages.debian.org/trixie-backports/rustc) | No by default; yes with backports on supported architectures. |
| [Ubuntu 26.10 (Stonking Stingray)](https://releases.ubuntu.com/26.10/) | [Default `rustc` 1.97.1](https://packages.ubuntu.com/stonking/rustc) | Yes. |
| Ubuntu 26.04 LTS (Resolute Raccoon) | [Default `rustc` 1.93.1](https://packages.ubuntu.com/resolute/rustc); [versioned `rustc-1.97` 1.97.1](https://packages.ubuntu.com/resolute-updates/rustc-1.97) | No by default; yes with the versioned compiler and matching Cargo. |
| Fedora Linux 45 | [Updated `rust` 1.100.1](https://packages.fedoraproject.org/pkgs/rust/rust/fedora-45-updates.html) | Yes. |
| Alpine Linux 3.25 | [Stable `rust` 1.100.1](https://pkgs.alpinelinux.org/package/v3.25/main/x86_64/rust) | Yes. |

At a 1.101 floor, none of these listed compiler packages would qualify. With
an older distro compiler, use a recent rustup toolchain where supported or
keep the last compatible Ritsu release and lockfile.

The upstream manifests for versions in [our lockfile](../Cargo.lock) declare
lower floors: [Tokio 1.55.0](https://docs.rs/crate/tokio/1.55.0/source/Cargo.toml.orig)
requires 1.85, [hyper 1.13.1](https://docs.rs/crate/hyper/1.13.1/source/Cargo.toml.orig)
requires 1.63, and [rustls 0.23.49](https://docs.rs/crate/rustls/0.23.49/source/Cargo.toml.orig)
requires 1.71. These are package claims, not checks of every upstream feature
or of a fresh downstream resolution.
