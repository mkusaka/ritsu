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
enter the kernel. The two unknown-edge columns distinguish indirect calls or
branches from unresolved direct transfers. `?` means reachability stops at
one of those edges, for example a vtable call, PLT thunk or unlabeled entry.
Unwind-only edges are not enumerated.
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
wake causes. A helper that exits during the `/proc` snapshot is not counted;
this is not a lifetime census of transient producer threads. One explicit
harness Waker call per `wake` operation need not activate a sleeping worker. Async callbacks are attributed where actually
executed, not included in the inclusive cost of the task that scheduled them.
No samples here measure contention cost, cache misses, branch prediction,
context-switch cost, the kernel's internal work or latency. For adoption, use
the matched multi-host throughput, CPU, p99 and help-delay checks.

## Example: counts, not a speed ranking

An arm64 Linux diagnostic of `952b045c` with Rust 1.101.0, Valgrind 3.24.0,
`N=40` and the harness above completed all 24 cells. These are the sum of
exclusive `Ir` per operation, rounded; the command prints the function rows,
syscalls, allocation counts, and the ELF-only RMW and fence estimates.

| Operation | Present | proto-lazy | Tokio |
| --- | ---: | ---: | ---: |
| Spawn and join | 4,165 | 3,023 | 3,843 |
| Cross-thread wake | 2,010 | 2,046 | 3,184 |
| Channel send and receive | 269 | 244 | 479 |
| Set and cancel timer | 839 | 1,283 | 878 |
| TCP echo | 677 | 4,061 | 1,314 |
| HTTP/1.1 | 11,579 | 12,193 | 9,666 |
| WebSocket | 5,795 | 8,760 | 22,129 |
| HTTP/2 | 27,320 | 26,162 | 23,224 |

For example, both Ritsu arms ran the same emitted 1,054-instruction
`channel_turn` poll body at 208 exclusive instructions/message. The difference
in the table is elsewhere in the process, not a faster channel in the prototype.
That body contains both channel branches, setup and error paths that need not
execute. Conversely the big Tokio WebSocket row includes about 16,346
instructions per message in libc `memset` in this run, across a call edge not
resolved in the linked executable. Signed net counts that should be nonnegative
(e.g. −0.05 channel syscalls in the prototype) show measurement noise, not
negative work. Inclusive deltas can be much less stable than self deltas when
startup/shutdown paths or recursive arcs change between samples.

The same-host `--operation echo --core ritsu --n 40 --compare 31bf66f8
5b14debd` replay gave +25.55 self instructions/op overall, including +2.10 in
`Attempt::poll` for TCP writes (+3 emitted instructions in the body). The
largest positive self delta was +17.02 in libc `malloc_consolidate` with no
ELF match. This sample shows where to inspect the interrupted-I/O change and
where allocator or scheduling variation can dominate; it is not a regression
verdict.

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

## Five places to investigate next

The ranking is by evidence and scope, not a prediction of CPU or p99. Keep the
blocked-worker and lost-notification controls in any trial.

| Priority | Path | Why start here |
| --- | --- | --- |
| 1 | Prototype `Lookout::leave` → `Shared::keep_watch` after a rest | Keep the resume signal and the fast first sample; see if the quiet confirmation can share an already-proved park transition rather than waking a second time. This needs a fresh lost-wake and blocked-worker argument. |
| 2 | `Duty::sleep` and `Shared::has_work` on light load | They account for 321 and 242 self instructions per prototype echo in the example. Try avoiding a second queue-lock acquisition when park already holds a valid empty observation; preserve offer and pinned-work checks. |
| 3 | `Queue::wait` and `Alarm::update` entering the light-load park | They account for 252 and 141 self instructions; keep an unchanged driver alarm without recomputing or programming it, if the clock and ownership protocol allow. Count event waits and timer updates separately. |
| 4 | `Driver::collect` → `Timers::take_due` in readiness-only batches | 191 and 100 self instructions per prototype echo. Skip timer-queue work only with a current empty or future-deadline observation; race it with the first insertion and with a due timer. |
| 5 | `Readiness::edge` → `Woken::append` and `Shared::deliver` | 146, 81 and 74 self instructions per prototype echo. Check whether the single-recipient case needs the same batching and placement as a burst. Keep the no-callback-under-lock rule and never delay another ready peer for batching. |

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

**Count result:** one arm64 Linux diagnostic per cell, 100 bursts and no
missing or wrong replies. Activations below exclude the blocking client.
Prototype worker wait-return reasons are separate counts, not a partition
of Linux activations. A dash means that arm has no prototype counter.

| Load / core | Activations | Lookout activations | Lookout signals / returns | Worker event / look / spare returns |
| --- | ---: | ---: | ---: | ---: |
| Eight peers / present | 934 | — | — | — |
| Eight peers / proto-lazy | 972 | 300 | 100 / 300 | 165 / 308 / 170 |
| Eight peers / Tokio | 466 | — | — | — |
| One peer / present | 505 | — | — | — |
| One peer / proto-lazy | 812 | 306 | 100 / 300 | 100 / 298 / 100 |
| One peer / Tokio | 100 | — | — | — |

The dedicated lookout's **three returns per rest** explain the repeatable part.
The first worker to leave rest signals the lookout. It then wakes at the 1 ms
baseline sample and again at the 10 ms quiet confirmation before resting.
Barring interference this is three additional activations per burst, about
30/s at the historical cadence, on the scale of the observed extra 34–37/s.
On the one-peer replay, present core worker plus reactor made 505 activations;
prototype workers made 506, and the lookout made another 306. On the eight-peer
replay, the present reactor alone activated 307 times, and the two prototype
workers made 672 activations vs 627 present worker activations. The +45 worker
activations and the lookout are distinct effects. The original server's
aggregate rates do not uniquely determine the per-thread split. The 308
prototype `wake_look` returns and 251 empty fetches make worker park/patrol,
not retries or application submissions, the next path to inspect. These are
measured causes in the diagnostic and an attribution for the historic gap,
not a retroactive per-thread trace of that run.

**Do not lengthen the patrol interval.** The 4 ms trial verified the same
number of replies. Light load had 53 fewer activations, but the eight-peer
sample had 173 more. The dedicated lookout count did not fall. These are
single count samples, so the paired latency/CPU verdict is unmeasured. The
trial also lengthens the worker help interval; no runtime default changed.

| 100 bursts, proto-lazy | Activations, 1 → 4 ms | Worker look returns | Empty fetches | Lookout signals / returns |
| --- | ---: | ---: | ---: | ---: |
| Eight peers | 972 → 1,145 (+173) | 308 → 334 | 251 → 256 | 100/300 → 100/303 |
| One peer | 812 → 759 (−53) | 298 → 269 | 272 → 191 | 100/300 → 100/300 |

| Observed category | Bound or gap |
| --- | --- |
| Dedicated lookout signals, returns and rescue | [Lookout park proof](../crates/ritsu-core-proto/proofs/lookout_park.rs) covers the arming transition and assumptions about the gate. The observation count includes timeout/spurious returns and is not bounded by the signal count. |
| Wake and retry decisions | [Proof kit, prefix work bounds](proof-kit.md) (integrate `proof/kit` first) proves at most successful Begins + 1 enqueue decisions in its task trace, including idle cancellation. It does not count epoll/futex wakeups or repeated calls to a waker. The [present retry proof](../crates/ritsu/proofs/retry.rs) covers its named transitions. Echo does not saturate admission. |
| H2 replies | The proof kit bounds returned Pong/ACK/Reset actions in the native H2 stream model by `control_sent + 128`. [Native output](../crates/ritsu-http/proofs/h2_output.rs) and [refunds](../crates/ritsu-http/proofs/h2_refunds.rs) give separate guarantees. None applies to the observed Hyper case, which verifies one response per stream. |
