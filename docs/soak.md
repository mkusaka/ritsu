# Runtime and file soak

## Run a bounded workload

Build the [example](../crates/ritsu/examples/soak.rs) separately. On Linux,
use a process timeout longer than the workload so a stuck poll or shutdown
cannot leave the job running:

```sh
cargo +stable build --release --locked -p ritsu --features uring --example soak
RITSU_REQUIRE_URING=1 RITSU_SOAK_SECONDS=150 timeout 180s target/release/examples/soak
```

Any value of `RITSU_REQUIRE_URING` requests native execution. Unset it and
`RITSU_STALL_MS` for automatic selection. Setting `RITSU_STALL_MS` instead
constructs a native driver with a stall timeout on Linux with `uring`.
Check `backend=Native` before citing a native result. The default workload
target is 60 seconds, not a shutdown deadline.

## What a round checks

Four workers with stealing run batches with a five-second async timeout.
Eight tasks each write and read a distinct 4 KiB block, check its contents
and race cancellation against a second read. A successful cancellation
requires `Interrupted`; otherwise the full read must complete. The example
checks buffer identity and return to the pool. It also aborts and joins
eight pending tasks and checks that their shared token is released.

The runtime and file driver shut down before the final file length check
(32 KiB). On Linux and macOS the example requests idle reactor shutdown
before the final descriptor sample. Where counts are available, growth
from the warmed baseline fails the run.

## Reading the report

The manual [native workflow](../.github/workflows/native-soak.yml) uses
7,200 seconds, a 7,500-second process timeout and a 3,000 ms stall limit.
The [report checker](../scripts/soak-report.py) validates counts, duration,
descriptor samples and the RSS trend. Samples come every 256 rounds. The
trend needs at least two minutes of data after a 30-second warmup. A short
smoke run need not supply it. Neither sampled peaks nor a flat trend rule
out leaks.

## Earlier runs

The [full record](record/soak.md) includes runs on retired schedulers.
Fault injection and HTTP loads below are separate experiments, not steps
of the example above.

- <a id="pooled-ticket-stealing-run"></a>[Pooled ticket-stealing run](record/soak.md#pooled-ticket-stealing-run)
- <a id="repeated-fault-timing"></a>[Repeated fault timing](record/soak.md#repeated-fault-timing)
- <a id="delayed-dispatch-alongside-notification-loss"></a>[Delayed dispatch alongside notification loss](record/soak.md#delayed-dispatch-alongside-notification-loss)
- <a id="sustained-descriptor-exhaustion"></a>[Sustained descriptor exhaustion](record/soak.md#sustained-descriptor-exhaustion)
- <a id="paired-same-process-descriptor-pressure"></a>[Paired same-process descriptor pressure](record/soak.md#paired-same-process-descriptor-pressure)
- <a id="local-http-verification-load"></a>[Local HTTP verification load](record/soak.md#local-http-verification-load)
- <a id="http-load-after-half-close-integration"></a>[HTTP load after half-close integration](record/soak.md#http-load-after-half-close-integration)
- <a id="paired-recovery-after-the-marker-enter-check"></a>[Paired recovery after the marker enter check](record/soak.md#paired-recovery-after-the-marker-enter-check)
- <a id="paired-recovery-with-interrupted-backup-submission"></a>[Paired recovery with interrupted backup submission](record/soak.md#paired-recovery-with-interrupted-backup-submission)
- <a id="same-process-mixed-recovery"></a>[Same-process mixed recovery](record/soak.md#same-process-mixed-recovery)
- <a id="ordered-reaper-recovery-replay"></a>[Ordered reaper recovery replay](record/soak.md#ordered-reaper-recovery-replay)
- <a id="recovery-during-capacity-reuse"></a>[Recovery during capacity reuse](record/soak.md#recovery-during-capacity-reuse)
- <a id="one-hour-of-concurrent-recovery"></a>[One hour of concurrent recovery](record/soak.md#one-hour-of-concurrent-recovery)
- <a id="repeated-recovery-and-shared-readiness-shutdown"></a>[Repeated recovery and shared readiness shutdown](record/soak.md#repeated-recovery-and-shared-readiness-shutdown)
