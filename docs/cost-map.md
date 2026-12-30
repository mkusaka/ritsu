# Function cost map

Use the map to find **which function executed more work**, not to decide which
core is faster. Compare commits on the same Linux host, with the same harness,
compiler and dependencies. Do not promote the map to a gate: the existing
[four instruction limits](zero-cost-checks.md) are for more stable operations.
[HTTP framing](http-framing.md#http1-proof-costs) shows both directions of failure:
fewer instructions need not lower CPU or p99, and more need not increase them.

```sh
# Linux x86-64 or arm64; install binutils, valgrind and strace first.
# Run from the root with Python 3.11+ and stable Rust 1.101.0.
python3 perf/cost-map.py > map.tsv
python3 perf/cost-map.py --compare BASE HEAD > diff.tsv
python3 perf/cost-map.py --operation wake --core proto-lazy --n 200 --top 20
python3 perf/cost-map.py --wake-counts --n 100
python3 perf/cost-map.py --wake-counts --n 100 --core proto-lazy --patrol-ms 4
```

Default: all operations and all three arms, all rows. `--top` only limits
printing. The comparison archives both commits and overlays the **same**
current measurement harness and lockfile; it does not switch branches or
silently take one arm from the working tree. If a baseline predates the
harness's APIs or dependency resolution, it will fail to build. Compare closer
revisions or explicitly port the same harness to both. The diff aggregates
emitted variants with the same displayed name, ignoring addresses and legacy
Rust symbol hashes. An inline decision can move cost between rows without
changing total instructions. Each executable is an ordinary optimized release
build except for fixed ELF addresses and unwind
tables for inspection; no allocator instrumentation in the instruction run.
Builds and traces are temporary. Use the manual [free-runner job](../.github/workflows/cost-map.yml),
not `check.sh affected`: this requires two release builds and three runs at each
sample size for every arm. We have not established a sub-60-second bound.

## What we count

| Operation | Unit and boundary | Ritsu / proto-lazy | Tokio |
| --- | --- | --- | --- |
| `spawn` | Submit one ready task and consume its join result, serially | Selected worker pool | Tokio worker pool |
| `wake` | Register one task waker and call it from a persistent foreign thread; wait for the resumed poll | Selected scheduler | Tokio scheduler |
| `channel` | Send then receive one value, bounded to eight; neither side waits for space or data | Same Ritsu MPSC | Tokio MPSC |
| `timer` | Poll a one-hour timer to Pending, then drop it; no expiry | Selected clock and cancellation path | Tokio timer |
| `echo` | 64 bytes over established loopback TCP and an exact echoed reply | Selected socket driver | Tokio TCP |
| `h1` | GET with one field, empty 200 response over reused TCP | Ritsu HTTP/1.1, selected socket driver | Hyper HTTP/1.1 |
| `ws` | One four-byte masked binary message and an exact unmasked echo | Ritsu WebSocket, selected socket driver | Tungstenite |
| `h2` | One HTTP/2 GET stream, verify 200 and END_STREAM; preface and SETTINGS outside the repeated work | Hyper with selected socket driver **and** stream executor | Same Hyper with Tokio |

Two workers, fixed inputs, one reused connection except in the burst diagnostic.
Every run checks results and fails if a response is missing or wrong. Peer
work is included in all instruction, allocation and syscall counts; filter
function rows to examine server work, not operation totals. The H2 row does
not measure Ritsu's private native H2 driver. The channel row does not measure
contention. WebSocket starts after the upgrade; none of these workloads uses TLS.

**Static columns:** `insns` is the emitted function body size in instructions,
not executed instructions. RMW counts locked x86 instructions, memory `xchg`,
ARM LSE RMW instructions and exclusive **store attempts** (a failed store is
still an attempt). Fences count explicit instructions. They do not count all
atomic loads/stores: e.g. a relaxed load may be an ordinary `mov` or `ldr`.
`lock-sites` and `alloc-sites` are named call sites, not locks successfully
acquired or allocations executed. Inlining and unrecognized names can erase
this attribution. `may-syscalls` follows direct local calls and tail transfers,
including linked syscall instructions and named wrappers. A wrapper may not
enter the kernel. `?` marks a call outside the linked graph, including dynamic
linking, indirect branches, some outlined entry points, and unwind callbacks.
CFA bytes come from unwind metadata, excluding the x86 return address; a
lower bound or `?` is not a frame limit, and this is not total call-stack depth.
Red-zone data, heap-stored coroutine frames and dynamic alloca are not included.

`min-local` and `max-acyclic-local` count paths through **one** emitted function,
without callee bodies, excluding backward edges. Branch feasibility and constant
loop bounds are not checked. A path may be an error or indirect exit; no
transitive worst-case estimate is made. `backedges` flags loops that need a source
argument before anyone can use a bound. The input for driver loops is number
of delivered events/worker turns; for a receive/write loop it is progress and
readiness/short-I/O retries; for protocol parsing it is bytes, fields or frames;
for a contended CAS or lock it is interfering operations and retries. Lifetime
loops also depend on shutdown, and allocator/libc/unknown loops need their own
contracts. A bound on bytes does not bound time waiting for the next wake.

**Counted columns:** `(2N − N) / N` of Callgrind `Ir`, plus exclusive counts of
matching RMW/fence addresses in the linked ELF only. Instruction addresses
keep generics distinct, but inlined instructions are attributed to the
containing machine function. Inclusive `Ir` adds the call-site attributed
cost; rows overlap, and recursive/context-split arcs are Callgrind's accounting,
not a unique total. Sum only self `Ir`; rows outside the linked executable
have no static match. Signed deltas near zero may come from scheduling,
libc, and startup/shutdown differences; do not clamp them to zero.

Separate runs use `strace -f -c` for all syscall invocations, including failures,
and an instrumented allocator for Rust global allocations and reallocations.
The instrumented run also counts Linux scheduling activations and prototype
wake causes. One explicit harness Waker call per `wake` operation need not
activate a sleeping worker. Async callbacks are attributed where actually
executed, not included in the inclusive cost of the task that scheduled them.
No samples here measure contention cost, cache misses, branch prediction,
context-switch cost, the kernel's internal work or latency. For adoption, use
the matched multi-host throughput, CPU, p99 and help-delay checks.

## Tools considered

| Tool | Static or run? | Why use it or not here? |
| --- | --- | --- |
| Release ASM / `cargo-show-asm` / release MIR | Static | ASM of the linked binary is the ground truth for footprints and offsets. `cargo-show-asm` is useful for one monomorph; MIR explains state transitions and storage before LLVM, not final instructions. Polls are separate invocations and many generic or inlined functions have no independent symbol. |
| LLVM optimization remarks, estimated block frequency | Static without PGO | Explain an inline decision or assumed hot branch. Estimates are not execution frequencies; PGO needs a run with representative inputs. Neither follows a waker vtable to a particular task. |
| `llvm-mca` | Static model | Useful for throughput/port pressure on a short straight-line block for one CPU; does not evaluate a scheduler, cache state, taken paths or syscalls. |
| Direct call graph, unwind tables / LLVM stack-size sections | Static | Linked direct edges and unwind data work without a nightly build; unknown callees and dynamic stack use stay unknown. A conventional stack analysis cannot count suspended future storage or asynchronously called code. |
| WCET tools and amortized proof | Static under assumptions | Need control-flow, hardware and environment bounds. A protocol argument can bound wakes, retries or frames, but not kernel time or unbounded external interference. Pair a relevant bound with the observed count instead of assuming a loop trip count. |
| Callgrind / Gungraun | Run | Callgrind gives instruction sites and call edges, including vtable callees that executed. Gungraun is useful for statistical microbench automation but would add another dependency; the program and Callgrind alone suffice. Neither sees in-kernel instructions. Valgrind changes scheduling. |
| `perf stat`, `strace`, kernel tracepoints/eBPF | Run | `perf stat` gives hardware totals when available, not semantic per-function costs. `strace` gets real syscall counts at the cost of perturbing the runs. Scheduler wakeup tracepoints and thread backtraces can distinguish causes when further attribution is needed; `/proc/*/schedstat` includes preemption. |

## After rest: what to count before changing the scheduler

The [three-host run 52836469238](https://github.com/mkusaka/ritsu/actions/runs/52836469238)
measures **scheduling activations**, not issued wakers. It sends eight echo
requests on already-open TCP connections after each 100 ms rest. Across
five rounds per host the server's median activations/s were:

| Host in run | Present | proto-lazy | Tokio | proto-lazy minus present |
| --- | ---: | ---: | ---: | ---: |
| 1 | 50.98 | 88.29 | 20.89 | +37.31 |
| 2 | 50.85 | 84.41 | 20.78 | +33.56 |
| 3 | 51.57 | 87.61 | 20.58 | +36.04 |

The raw artifact has only aggregate counters. To distinguish possible causes,
count the dedicated lookout's condition-variable returns, worker event, look,
spare and task wakes, and scheduling activations by thread. The replay's
blocking peer lives in the same process; exclude `activations/cost-work` (the
client) before comparing with the Actions server-only metric. This is a similar
workload, not a replay of every placement and thread in the original run. For
these diagnostics the unit is a burst, not a reply.

**Criteria before the trial:** With 100 bursts and exactly 800 verified replies,
report total server activations and causes per burst. Light load repeats with
one peer and 100 verified replies. Compare 1 ms against a diagnostic 4 ms patrol;
if worker `wake_look` drops without the dedicated lookout return count moving,
that separates patrol from the lookout. Do not adopt a longer interval if it
changes the help contract. Repeat on three separate Actions hosts before making
any CPU, tail or help claim; this tool itself does not take timings.

| Observed category | Bound or gap |
| --- | --- |
| Dedicated lookout signals, returns and rescue | [Lookout park proof](../crates/ritsu-core-proto/proofs/lookout_park.rs) covers the arming transition and assumptions about the gate. The observation count includes timeout/spurious returns and is not bounded by the signal count. |
| Wake and retry decisions | [Proof kit, prefix work bounds](proof-kit.md) (integrate `proof/kit` first) proves at most successful Begins + 1 enqueue decisions in its task trace, including idle cancellation. It does not count epoll/futex wakeups or repeated calls to a waker. The [present retry proof](../crates/ritsu/proofs/retry.rs) covers its named transitions. Echo does not saturate admission. |
| H2 replies | The proof kit bounds returned Pong/ACK/Reset actions in the native H2 stream model by `control_sent + 128`. [Native output](../crates/ritsu-http/proofs/h2_output.rs) and [refunds](../crates/ritsu-http/proofs/h2_refunds.rs) give separate guarantees. None applies to the observed Hyper case, which verifies one response per stream. |
