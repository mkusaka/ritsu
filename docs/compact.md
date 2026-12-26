# Compact owner-local tasks

Enable `compact` and construct `ritsu::compact::Executor::with_capacity(n)`.
The Rust runtime has no async-task dependency in any feature configuration.
The independent perf workspace still compares against it. The compact CI
job inspects the normal workspace dependency tree with all features enabled.

## Ownership

- A single pinned box holds each future and its typed result slot.
  A private trait erases the future type. Safe projection via pin-project-lite
  drops the future in place and fills the output. Join supplies an empty,
  type-checked Option through Any. There is no boxed result or join channel.
- A local registry stores the observer, generation and phase. The executor
  takes the pinned box out before polling and holds no registry borrow
  across a poll, callback or user destructor. A lease restores a pending
  job or releases its slot on cancellation or panic. Ready wins a concurrent
  cancellation request. A panic propagates to the driver.
- An attached result retains its box and index through join or handle drop.
  Completed results survive executor destruction. Detached jobs discard their
  results. Outstanding handles can retain the registry's high-water capacity.
  Very large inputs and results occupy separate fields in the same allocation.
- Only the notification signal crosses threads. A signal uses the shared
  verus-async machine, including wake coalescing during a poll. It refers
  weakly to the scheduler. The executor reuses one retired signal only when
  Arc::get_mut proves exclusive access. Pending jobs and retained wakers
  can require additional signal allocations. A stale signal stays terminal.

The [Verus checks](../crates/ritsu/proofs/compact.rs) cover the production
generation, abort, publication and extraction functions. They show a
previous generation cannot cancel a new one and a non-Copy value can be
transferred once given empty destinations. Pin projection, registry and
free-list invariants, Arc uniqueness, Any type matching, callback behavior
and destruction remain outside this witness. The crate forbids unsafe code.

## Measurements

Run `bash scripts/check.sh compact` on Linux. Local measurements used
rustc 1.101.0, x86_64 AMD EPYC 9V74 and the System allocator via stats_alloc.
[Ten fresh executors](../perf/cold.csv) per case gave identical counts for
an immediate usize result. Unreserved includes allocation of the first signal.

| Case | Setup | Spawn | Poll | Join | Close | Total allocations | Bytes allocated |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Reference | 2 | 5 | 1 | 1 | 0 | 9 | 480 |
| Compact reserved for one | 5 | 1 | 0 | 0 | 0 | 6 | 288 |
| Compact unreserved | 2 | 3 | 1 | 0 | 0 | 6 | 504 |

The reserved spawn allocated 24 bytes. The [overlap probe](../perf/compact-signals.csv)
shows the limit of this result. For 128 concurrent self-waking tasks,
spawn allocated 128 bodies. Their first pending polls allocated 127 more
signals. Ten additional rounds of polls allocated nothing. CI checks
these phases separately.

[Raw burst data](../perf/burst.csv) includes 128 tasks and a preallocated
handle vector outside the measured region. In [paired runs](../perf/compact-native.csv)
the baseline was the release burst binary built at b783fae. Alternate
process order for six rounds, omitting sample zero per process. Medians
below use 66 samples per configuration. Both timestamps measure from
before setup. Live bytes are sampled after setup, submission, polling,
joining and shutdown.

| Case | First tick (ns) | All joins (ns) | Total allocations | Reallocations | Sampled peak bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Reference in current build | 8,087.5 | 17,797 | 390 | 20 | 21,624 |
| Prior compact reserved | 4,873 | 11,703 | 132 | 0 | 22,680 |
| Native compact reserved | 3,945.5 | 11,442 | 133 | 0 | 14,528 |
| Native compact unreserved | 4,767.5 | 12,229 | 133 | 10 | 14,528 |

The sampled peak fell by 36 percent, with one extra setup allocation.
The small change through join may be noise. Immediate tasks on a shared
host cannot establish performance under I/O contention. Keep opt-in.

## Cooperative dispatch

Run the release perf binary cooperative. Each variant submits 64 local
tasks to one driver and joins their checked sums over 4,096 operations
each. Explicit yield variants relinquish every 64 operations. Automatic
charging checks every operation. Driver construction is excluded. Rotate
the order, discard warmup and retain twelve samples per variant on Linux
x86_64 EPYC 9V74, stable 1.101.0.

With no ready root, dequeue under the existing ready guard. A pending
self-wake can use the live owner reference directly. The root retains
priority and can return without consuming a peer. External wakes still
upgrade the weak scheduler and notify a sleeping owner.

| Median batch time in microseconds | [Before](../perf/cooperative-before.csv) | [After](../perf/cooperative.csv) |
| --- | ---: | ---: |
| Tokio LocalSet explicit yield | 667 | 629 |
| Compact explicit yield | 937 | 623 |
| Compact automatic checkpoint | 919 | 870 |

Automatic checks cost more than explicitly placed yields here. This
comparison measures a local workload, excludes remote stealing and
does not justify changing the default executor.
