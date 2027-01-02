# Rust version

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
