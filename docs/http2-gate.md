# Native HTTP/2 promotion gate

**No promotion or decision to expose the server.** Users can opt into the
public listener with `unstable-h2`; that feature is outside compatibility
promises. Use hyper through `ritsu-compat` for supported deployments until
promotion. The performance command below is one part of release authorization,
not a substitute for review, a proof, or a soak.

## Conditions already on record

| Source | Condition for stable native serving | Open or qualified evidence |
| --- | --- | --- |
| [Roadmap](plan.md#goal), [1.0 checklist](one-zero.md), [stage 2](task-core-stage2.md) | HTTP/2 is required for 1.0; server first, after the moving core replaces the current one. Recheck correctness and security on shipping code, publish remaining proof assumptions, and pass a long soak and a real application. | The present core is still default; a free run on it cannot qualify. The 24 h or longer release soak, overload recovery, real application and release candidate must be recorded separately. |
| [Listener trial](one-server.md#criteria-before-testing), [decisions 0469–0476](decisions.md#decisions) | Keep typed H1 compatible; same application over H1/H2 over explicit prior knowledge and TLS H2/H1/no ALPN; no sniffing, parser fallback, h2c Upgrade, extended CONNECT or new defaults, wire limits, production dependencies or unsafe for the integration. Verify full duplex, exact records/trailers, pending I/O, clean drain and count cut with both versions, demo chat/upgrade/shutdown and independent curl over both versions. | Settle stable names and ALPN preference with the owner. H1 WebSocket remains in scope; H2 WebSocket and server push are not release requirements. See [supervision and limits](one-server.md#supervision-and-header-policy-follow-up) for cancellation/panic/straggler identity and limit checks; peer smoke is 32/32 good replies, p99 ≤500 ms, all expected dispositions. |
| [Step 7](http2-design.md#independently-landable-steps), [age contract](http2-api.md#limits-that-applications-meet) | Real TCP and TLS listener, differential/conformance and soak; two GOAWAYs with final cut after PING ACK or ≤10 s after age notice; retire connections by default at 1 h without cutting already-admitted work at age; their own deadlines still apply. | Driver evidence exists, but recheck through the public listener on the replacement. |
| [D1–D14](http2-design.md#driver-acceptance-tests), [security design](security-design.md#http2-server), [audits](security-protocols.md) | Replay all driver cases: admission/reset/credit/charges, full controls, short writes/EOF, no input after fatal error, bounded turns and timers, wrong protocol, field/trailer handling, early reply, pre-ACK bursts and stalled upload. Prove the production transitions and run defect controls; check generated histories, blocking, cancellation, panic, migration, fairness and cleanup; fuzz framing/HPACK/composed streams and the driver. No applicable open attack finding. | The partial proofs are not a cancellation/wake/ownership proof of the whole listener. Document the authority/certificate/421 policy, raw routing and handler-owned work. Listener peer replays do not yet cover every lower-level case. Held streams can still fill the shared budget; have the owner settle isolation, not count refusals as a throughput win. |
| [Conformance and differential](http2-design.md#evidence-before-enabling), [exact h2spec exceptions](http2-design.md#h2spec-differences) | Pinned h2spec H2 and HPACK over plain and TLS, exactly the known exceptions and live-stream replay, no blanket exclusions. Independent clients and same scripted cases against hyper/h2; compare decoded semantics, error scope and retry cut, not frame packing. | Keep release evidence on the exact commit, not only the old private-driver fixture. |
| [Dedicated performance](http2-design.md#is-it-worth-maintaining), [research follow-up](research-http2.md#next-experiment-and-proof-boundary-proposal) | No safety, shutdown or soak failure. Across busy small and mixed cells, no CPU, p99 or goodput regression beyond 3% against the better matched hyper arm per metric, and no H1 regression >3% against unchanged H1. Require a primary CPU or goodput win ≥10%, or a bounded-resource guarantee hyper cannot give at parity. Dedicated hosts, 7 paired rounds, intervals, plain/TLS and local/20 ms RTT, 1/8/12 workers and feasible 1/64/1,000-connection × 1/32/100-stream pairs. Report stock hyper separately; sized replies including a GiB download, uploads, a stalled reader beside small requests, spaced/burst arrivals and saturation. Report p50/p99/p99.9, RSS, allocations, wire bytes, wakes, futexes, syscalls, stripped size and dependencies. | Research adds help within **about** 1 ms, not a defined percentile/load. Record help separately and settle the exact test before release. Unconclusive or client-limited cells do not pass. |

### Conflicts and gaps

- HTTP/2 is required, but a second native stack is conditional. If it does not
  qualify, keep Compat and have the owner explicitly decide whether supported
  hyper serving through Compat satisfies 1.0; do not publish native on a miss.
- The old [100-stream comparison](http2-measure.md#paced-100-stream-screen-fixed-before-dispatch)
  uses a 3% duplicate bound and a 10% win in all four cells to claim a win, not
  to ship. The later [request-cost rollout](http2-measure.md#rules) uses 5% p99,
  two layouts and many more hosts, against a previous native build; it does not
  override the adoption limit of 3%. Do not compare their verdicts.
- D10's no-ALPN close describes an H2-only fixture, not the mixed listener's H1
  policy. D9's 64-frame ceiling and an observed 32-frame turn are not equivalent
  settings; preserve the ceiling. Candidate integration passing is not stable
  adoption, and the historic 'private' label in early benchmark results predates
  the public opt-in.
- The dedicated design does not define host count, primary workload, offered
  rates, a memory regression rule, evidence format or an H1 version control.
  The numeric contract below fills the smoke/rehearsal gaps without relaxing
  any earlier release condition. Open release inputs: approved dedicated
  topology/load and help test, exact H1 reference, signed-off isolation and
  alternative bounded-resource evidence if there is no ≥10% win.

## Rehearsal contract (fixed before timing)

Compare the public `serve_requests` H2 and H1 arms, matched hyper/h2 on Ritsu
and Tokio, and stock hyper/h2 on Tokio. For H1, one HTTP/1.1 request per
connection at a time, so the 100-request wave uses 100 connections instead of
one. The mixed H1 peer holds a separate connection; H2 holds one sibling
stream on the same connection. These two rows compare deployment shapes, not
an equal number of sockets. Only H2 vs matched hyper is like for like there.
Same public listener, handler, limits and TLS provider for both native arms;
same peer paths over both protocols. Hyper receive windows are matched at
65,535 bytes per stream, 1 MiB per connection, with a 100-stream limit;
stock leaves hyper's window and stream settings alone. TLS uses the same
provider and certificate shape and checks the exact negotiated ALPN. No
protocol credit is increased on native. The perf lockfile pins hyper/h2.

Use one fresh server and independent peer per sample on four available Linux
CPUs (one server CPU, one reserved, and one each for the peer and its isolated
[pacer](http2-attribution.md#peer-and-invocation); keep physical siblings separate
where topology permits). Seven rotating and reversed blocks on each
of three fresh x86-64 and three ARM64 runners, by transport; save raw data and
pair before taking host medians. Run the same native H2 binary a second time,
without a rebuild, in every block. Run a separate native H2 arm on the small
GET with 1 ms of server-thread CPU spin per request, so the control amplifies
CPU and p99 without changing work sent on the wire; require both losses beyond
3% on each architecture in at least two complete hosts. This tests a large
loss, not sensitivity to 3%. Shared runners never supply a release verdict.

| Cell | Rehearsal work per arm |
| --- | --- |
| Small | 1,024 serial 64 B GET replies, warm connection, closed loop |
| Reply16k / upload | 256 serial 16 KiB replies / 32 serial 1 MiB uploads with 64 B replies |
| Burst100 / mixed | 16 bursts at 100 ms intervals (1,000 requests/s offered), 100 slots per burst; mixed holds a large response unread on one connection beside serial small replies (512 spaced at 5 ms) |
| Duplex | 128 RPC-like calls: four ordered 4 KiB records each way, echo each before sending the next, check final status trailer; not a gRPC library test |
| Churn | 128 serial fresh TCP (and TLS, when selected) connections, a checked GET then close; includes handshake and connection disposal |
| Memory | 32 warm idle connections, then keep one live exchange per H1 connection or 16/H2 connection parked after one round trip with upload still open. Measure server RSS and private resident bytes at baseline, both plateaus and after exchange retirement; subtract adjacent plateaus and normalize by count. These are resident slopes, not allocator charges or kernel memory. |

The timed peer must validate status, protocol, payload bytes, count and the
streaming trailer; error, timeout, failed retirement or zero/non-finite CPU
or p99 voids the sample. Guard client CPU at <80% per peer thread and paced
launch lag at ≤500 µs p99, excluding time already spent finishing the previous
operation on that lane. Do not turn slow replies into a valid latency win.
Require seven paired observations for the loss control and publish incomplete
cells separately. The duplicate's median CPU and p99 ratios must be within 3%
of unity on each qualifying host before treating it as matched; call other
cells noisy. Report worst cells even when inconclusive, with hypotheses rather
than causal attribution. A free-run result never changes a limit.

The proposed dedicated resident-memory comparison is H2 versus the smaller
matched hyper footprint, at equal connection and stream counts: no more than
10% plus one OS page per unit, only on positive measured plateaus with a
paired interval. This allows coarse RSS/allocation effects without ignoring
capacity; report H1 too, but do not gate a 16-stream slope against a one-stream
slope. This is a proposal, not a previously accepted limit. For dedicated
performance use at least three independent hosts per architecture (the
rehearsal minimum; add hosts if intervals cross a bound), seven rotated rounds
per host and two-sided paired 95% intervals. Predeclare busy small and mixed
as primary to avoid picking a winning workload after seeing results. Exact
release fixture, isolation tests, host/load settings and non-performance
requirements remain an owner/integrator sign-off, not a CLI bypass.

## Commands

From the fixture branch, pin the current main SHA independently of the branch
under test. This dispatch measures main's production sources, with only the
perf fixture overlaid by `dissect.yml`:

```sh
subject=$(git ls-remote origin refs/heads/main | cut -f1)
gh workflow run dissect.yml --ref YOUR_FIXTURE_BRANCH -f group=h2-gate -f revision="$subject"
```

Download the run's six `h2-gate-*` artifacts into `runs`. One command checks
host/revision identity, pairs the rows, reports comparisons and reads the
planted loss without issuing a promotion verdict:

```sh
python3 -B perf/h2_gate.py judge runs/h2-gate-*/gate/samples.csv
```

For a future dedicated candidate, build the same fixture against the agreed
unchanged public-listener H1 reference and retain its binary and SHA; use
`run --tier dedicated --h1-baseline PATH --h1-revision SHA --workers N --rtt MS
--server-cpus LIST --peer-cpus LIST --pacer-cpu CPU --output DIR` on each independently
identified host. The H1 baseline arm uses only H1 from that binary; the
same-tree H1 comparison alone is not a no-regression check. Verify CPU topology
and the configured RTT outside the fixture before each run. The 20 ms cells
space arrivals by at least five RTTs so a single lane is not offered requests
faster than its reference can complete them. The dedicated matrix adds 64 and
1,000 connections, depth 32, a saturated mixed cell and a GiB download.
Keep raw rows, host metadata, and the separate counts and proof artifacts.

```sh
python3 -B perf/h2_gate.py judge --tier dedicated --evidence release-evidence.json dedicated/*/samples.csv
```

`release-evidence.json` is a reviewed manifest, not a set of booleans: give the
full `revision` and a reference for every [prerequisite](../perf/h2_gate.py)
listed under `EVIDENCE`. No free artifact can qualify. Exit 0 means the numeric
limits and supplied attestations qualified, 1 means a numeric miss or no win
in the same primary cell on both architectures, and 2 means incomplete or
inconclusive. The non-numeric unique-bound alternative requires owner review.
Evidence such as a 24 h soak and the help/latency check is produced separately;
the command does not run those tests, authorize release, or change features.

## Client for 1.0

There is no native public HTTP/2 client in `ritsu-http`. The protocol crate's
server state machine is not a client. There **is** an in-tree public integration:
[hyper through `ritsu-compat`](../crates/ritsu-compat/README.md#https-client-with-http2),
with a runnable TLS ALPN example, multiplexed senders and a
[hyper-util pool test](../crates/ritsu-compat/tests/pool.rs). The adaptor does
not choose deadlines, budgets, retries or origin policy for the caller.

The owner selected **Hyper through `ritsu-compat` for the supported 1.0 HTTP/2
client** ([decision 0495](decisions.md#decisions)). Document and test it on the replacement: TLS
verify and ALPN with H1 fallback, prior knowledge if advertised, bounded
multiplexing/pooling, duplex and trailers, stream reset/cancel, bounded total
request and shutdown, and retry only where the GOAWAY cut or method/body
semantics make it safe. Verify origin isolation and do not pool across an
unvalidated second origin. A native client is a
[feature candidate](feature-candidates.md#larger-or-policy-dependent-additions), not a 1.0 condition. It would need its own state machine and limits for peer SETTINGS,
PUSH_PROMISE refusal, reconnect, retry, cancellation and proof/conformance
evidence. Do not infer any of that from the native server.
