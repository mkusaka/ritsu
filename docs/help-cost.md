# CPU and latency cost of the blocked-poll help promise

## Predictions fixed before dispatch

The owner is asking what regular help costs, not which design to adopt.
No acceptance threshold changes. The experiment uses the unfrozen shared
base at `f5245e3f`. The rejected one-clock arm `c039f0bf` changes the driver,
alarm enrollment and lookout source and cannot be selected from this base
by build flags; it is not a second sweep here.

- The archived 0.72 / 0.85 no-look serial-CPU ratios (x86-64 / ARM64) predict
  a larger reduction for spaced single arrivals than bursts. Under a simple
  periodic-cost model fixed 3 ms saves about two thirds of the removable
  CPU from 1 ms; 10 ms saves about nine tenths. Keep the original adaptive
  cadence as an anchor; fixed 1 ms is not its 10 ms demotion or confirmation.
- A helper that needs two observations can miss 3 ms already at 3 ms per
  look. The no-look control should expose the complete 50 ms blocked poll.
  A timestamp on poll entry may remove one sampling interval, but a
  timestamp alone cannot wake a sleeping helper after late publication.
- The same-build slope can attribute work to scheduled looks, not every
  remaining cost to moving tasks: event waits, timer service and queue
  sharing remain. A residual Xeon tail can occur before Linux makes a
  waiter runnable. Timer slack, guest idle state and actual dispatch are
  distinct; record the kernel/CPU and default slack without changing them.

Compare five free Linux hosts per architecture, ten rotated matched rounds
with the two-worker present and Tokio controls each repeated. Use one
binary per runtime/workload on each host. The disposable base adds only a
clock override: fixed 1, 3, 5, 10, 20 ms and no regular look in the window;
blocking I/O and timer coverage, immediate offers, and the nap predicate
stay. Keep load/CPU placement the same across arms. `single-1000` is 1,000
single arrivals/s, 64 reused connections and 64-byte replies. The two
5,000/s echo loads use the existing arrival shapes. HTTP/1.1 is one
reused connection, a checked 64-byte response in the protocol fixture
(not public-runtime migration evidence). The serial sleep requests 1 ms;
p99 is total time to resume, not just excess after expiry.

Require eight complete valid matched rounds on each of five hosts per
architecture and cell, or report a partial curve explicitly. Use per-host
ratios of medians paired to each control; show repeated-control spread.
Compare echo CPU to the existing 1.03 limit against both controls and held
p99 to 3 ms; lower-load, sleep and HTTP comparisons are diagnostic, not
new gates. Record held p99 and maximum for two assigned logical CPUs, one
logical CPU and half quota; verify actual throttling, retain raw blocks,
and report loss, not a censored latency. No measured curve qualifies stage 1.
