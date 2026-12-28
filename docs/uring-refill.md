# File ring refill: wait choice and Linux gates

[The owner](uring.md#kernel-ownership-boundary) polls the ring and an
external eventfd only when partly occupied. A one-shot `PollAdd` could
combine submission and waiting in one enter. But it would take SQ space,
add a non-data CQE and require rearming. On failure the reaper would have
to keep the fd alive, signal or cancel the poll and distinguish its CQE
(and any cancel CQE) from data and drain markers. A sleeping poll can hold
up `IO_DRAIN`. External poll costs a separate wait but leaves every active
CQE attributable to a live flight and no wake request to reap.

## Reproduce on an idle Linux runner

No native counts or timing results yet. Use the same release compiler,
runner and [probe](../crates/ritsu/src/uring/refill_tests.rs) for both
revisions. Copy that test file onto the test-only revision before the
refill commit. Build each with `cargo +stable test --locked -p ritsu --lib
--features uring --release --no-run`. Save the printed test executable
from each build as `before` and `after`. First run the four ordinary
`uring::refill_tests` cases with `RITSU_REQUIRE_URING=1`: the slow socket
is released by the cached reply or by a one-second watchdog.

For syscall counts run each binary separately, outside Cargo:

```sh
set -eu
test_name=uring::refill_tests::refill_measurement
for exe in before after; do
  for depth in 1 32; do
    dir=$(mktemp -d)
    RITSU_REFILL_DEPTH=$depth timeout 120s strace -ff -qq -y -o "$dir/calls" \
      "./$exe" --exact "$test_name" --ignored --nocapture
    echo "$exe depth=$depth"
    awk '/^[[:alnum:]_]+\(/ {total++}
         /^io_uring_enter\(/ {enter++} /^(p?poll)\(/ {poll++}
         /^read\(.*<.*eventfd/ {rd++} /^write\(.*<.*eventfd/ {wr++}
         END {n=16384+256; print "enter, poll, eventfd read/write, all per op:",
              enter/n, poll/n, rd/n, wr/n, total/n}' "$dir"/calls.*
  done
done
```

Counts include test startup, warmup, descriptor cloning and teardown.
For times omit `strace` and alternate binary order across seven pairs.
Depth 2 reports admission-to-reply `cached_beside_slow_ns` beside a 1 s
socket read; require less than 1,000,000 ns. Depths 1 and 32 report
`elapsed_ns` for 16,384 cached 4 KiB reads after warmup. Require median
paired throughput ratio (`before_ns / after_ns`) at least 0.97 at each
depth. Do not land without these checks.
