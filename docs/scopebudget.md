# Shared test budgets

`scopebudget` is an unpublished working name, not a package or publication
commitment. It replaces path-included meters in test executables with one
explicit dev-dependency. Runtime and protocol tests keep their own fixtures.
The [reusable-crates survey](https://github.com/mkusaka/ritsu/blob/a4a7a390/docs/reusable-crates.md#one-small-test-crate-not-seven)
explains why CI judges, disassemblers and native collectors stay outside it.

`Scope::new(name, level)` names what the test observes. `Allow`, `Warn` and
`Deny` control what to do with `Pass`, `Over`, `Inconclusive` and `NotFound`;
levels do not change a verdict. Each macro returns the original value and
verdict. The five macro docs are runnable examples.

| Macro | Evidence and limit |
| --- | --- |
| `assert_heap!` | Selects a synchronous cohort using an explicitly installed test allocator. Use `Heap::poll` for selected future polls. It matches addresses across unmarked frees; it counts neither allocator-elided objects nor unrelated FFI allocations. |
| `assert_stack!` | With `stack`, the optional painted watermark only measures changed bytes of an executed synchronous call on a supported pthread. The same sampler covers selected polls. Unsupported targets and incomplete low readings cannot pass. |
| `assert_future_size!` | Reads the type's layout without polling; it does not measure stack use, allocation or compiler-elided copies. |
| `assert_wakes!` | Reads an explicit monotone observer counter around synchronous work. Other producers must not write to it during the window. A reset that makes the counter go backwards is inconclusive. Not a scheduler-activation or syscall count. |
| `assert_copy_budget!` | Opt-in `copy` checks bytes seen by the linked copy hook and increments seen by the instrumented Arc. Nested or absent capture is inconclusive. Inline copies, uninstrumented Arc and other threads are outside the window. |

No product crate has a normal dependency on the crate. The standalone
performance workspace uses it for its diagnostic executable only, and archived
profiles can still stage the cheap process counter as a leaf file. The
[proof-gap inventory](proof-gaps.txt) lists eight now-visible measurement
paths: scoped allocator bookkeeping, process totals and native stack sampling.
Executable controls cover these paths, not a proof of the collectors. The
process meter and scoped allocator intentionally account for reallocations
differently; the two stack scans use different assembly instruction sets.

## Reproduce

```sh
cargo +stable test --locked -p scopebudget --all-features
MIRIFLAGS=-Zmiri-strict-provenance cargo +nightly miri test --locked -p scopebudget --all-features
bash scripts/memory-release.sh
```

Miri checks the allocator's pointer forwarding, cross-thread accounting,
cleanup and fallback cases. The process census test runs without libtest so
no harness thread can allocate between its exact snapshots. Miri does not
execute native assembly, pthread
stack inspection, the unwinder, or the linked copy hook. Native stack tests
exercise cold and shallow branches separately. Production products do not
link the instruments; the release fixture compares emitted instructions and
symbols and then proves its optimized test still measures an allocation.

Linux x86-64 Memory assertions CI runs `scripts/scopebudget-copy.py` once
with the checked-in [diagnostic fixture](../perf/copy_sites.c).
It builds an isolated Rust 1.101.0 sysroot and links the C fixture only into
the `copy_hook` test. The runner demands one passing native control; a test
binary that compiled without the hook could otherwise report zero tests.
