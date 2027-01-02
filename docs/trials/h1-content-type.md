# Share fixed HTTP/1.1 Content-Type records

- Board ID: `h1-content-type`; latest stage: Adopted · decision 0676.
- Rounds: 4; latest result: all 42 timing cells passed; one allocation and 49 requested bytes saved per ordinary text reply.
- Next: Qualify the combined train; the recorded timing applies only to the measured revision.

## Round 4, 2027-01-04

### Plan

Apply the [pre-run limits](../http1-allocations.md#criteria-fixed-before-measurement)
and the judge shipped with the run: at most 1.03× CPU/reply, 1.05× p99, and at
least 0.97× throughput at each architecture's host median. The existing 1.20×
one-host loss cap excludes paced p99. Use ten rotated rounds, four arms, at
least eight valid rounds per host and 90% of hosts per architecture. Require
one fewer allocation on the target workload, no higher requested or idle
bytes, and no higher instructions. The 1.10× Hyper comparison is a separate
historical target, not the matched-control adoption limit.

### Do

[Run 53290653908](https://github.com/mkusaka/ritsu/actions/runs/53290653908)
used `c530ee09` versus `4297a1fc`, Rust 1.101.0, 25 hosted Linux runners per
architecture (AMD EPYC and Intel Xeon; Neoverse N2 and V3). It ran the default
14 cases; ARM64 host 1 profiled `text1` separately. The archived `samples.csv`
files and `h1-screen-aarch64-1` profile are the raw timing/instruction evidence.
Replay those samples with `perf/http1_screen.py judge` at `c530ee09`.

### Check

**Pass: 42/42 timing cells.** Below are host medians and observed min–max
ratios, not confidence intervals. The trial pools the log effects of the two
trial and two control builds within each host; the duplicate column is the
second control versus the first. All cells retained the required coverage;
ARM64 `get1-paced` had 24 valid hosts (host 7 had seven valid rounds). The
original rule retains paced p99 excursions in the evidence without applying
the one-host cap. Windowed text throughput was 1.020× on each architecture.

| Case | Architecture | Hosts | CPU/reply × | p99 × | Duplicate CPU × | Duplicate p99 × |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| get1-window | x86_64 | 10 | 0.998 [0.994–1.000] | 0.995 [0.979–1.003] | 0.999 [0.995–1.009] | 0.998 [0.961–1.018] |
| get1-window | aarch64 | 10 | 1.001 [0.967–1.007] | 1.002 [0.961–1.008] | 1.001 [0.950–1.009] | 1.003 [0.939–1.013] |
| get1-paced | x86_64 | 25 | 1.000 [0.964–1.010] | 0.985 [0.608–1.127] | 1.003 [0.940–1.030] | 0.998 [0.449–1.813] |
| get1-paced | aarch64 | 24 | 0.999 [0.937–1.057] | 0.997 [0.946–1.039] | 1.005 [0.937–1.115] | 0.998 [0.953–1.039] |
| get10-window | x86_64 | 10 | 0.998 [0.980–1.003] | 0.995 [0.973–1.020] | 1.002 [0.994–1.014] | 0.997 [0.981–1.024] |
| get10-window | aarch64 | 10 | 1.002 [0.972–1.007] | 1.002 [0.966–1.015] | 0.997 [0.965–1.010] | 0.996 [0.948–1.032] |
| get10-paced | x86_64 | 25 | 0.999 [0.975–1.023] | 0.998 [0.495–1.768] | 0.998 [0.946–1.020] | 0.990 [0.417–1.463] |
| get10-paced | aarch64 | 25 | 1.000 [0.960–1.040] | 1.001 [0.976–1.044] | 1.004 [0.943–1.091] | 1.003 [0.966–1.414] |
| get30-window | x86_64 | 10 | 0.991 [0.960–1.035] | 0.996 [0.976–1.032] | 1.010 [0.971–1.019] | 1.001 [0.959–1.019] |
| get30-window | aarch64 | 10 | 1.001 [0.990–1.008] | 1.003 [0.991–1.015] | 1.001 [0.974–1.004] | 1.000 [0.962–1.009] |
| get30-paced | x86_64 | 25 | 1.001 [0.977–1.021] | 0.970 [0.570–1.885] | 1.000 [0.971–1.031] | 1.004 [0.446–3.022] |
| get30-paced | aarch64 | 25 | 1.002 [0.939–1.055] | 1.001 [0.964–1.053] | 1.003 [0.969–1.045] | 1.001 [0.846–1.113] |
| post1k-window | x86_64 | 10 | 0.997 [0.991–1.000] | 1.001 [0.992–1.018] | 0.999 [0.995–1.010] | 1.007 [0.970–1.015] |
| post1k-window | aarch64 | 10 | 1.001 [0.990–1.005] | 1.001 [0.981–1.013] | 0.999 [0.968–1.018] | 0.998 [0.964–1.028] |
| post1k-paced | x86_64 | 25 | 0.996 [0.976–1.010] | 0.986 [0.664–1.128] | 1.003 [0.962–1.043] | 0.986 [0.242–3.669] |
| post1k-paced | aarch64 | 25 | 1.000 [0.953–1.039] | 0.998 [0.948–1.032] | 0.996 [0.913–1.052] | 0.993 [0.919–1.044] |
| reply1k-window | x86_64 | 10 | 0.995 [0.987–1.000] | 0.993 [0.975–1.008] | 0.999 [0.989–1.009] | 1.003 [0.971–1.013] |
| reply1k-window | aarch64 | 10 | 0.999 [0.984–1.010] | 1.000 [0.978–1.025] | 0.999 [0.958–1.009] | 0.994 [0.940–1.021] |
| reply1k-paced | x86_64 | 25 | 1.001 [0.990–1.026] | 1.011 [0.531–2.087] | 1.000 [0.983–1.025] | 0.999 [0.324–3.371] |
| reply1k-paced | aarch64 | 25 | 1.001 [0.961–1.118] | 0.998 [0.907–1.037] | 1.001 [0.930–1.058] | 1.002 [0.951–1.519] |
| text1-window | x86_64 | 10 | 0.981 [0.977–0.993] | 0.977 [0.965–0.990] | 0.999 [0.998–1.003] | 0.999 [0.990–1.007] |
| text1-window | aarch64 | 10 | 0.981 [0.968–0.987] | 0.981 [0.966–0.989] | 0.999 [0.967–1.004] | 0.999 [0.962–1.001] |
| text1-paced | x86_64 | 25 | 0.992 [0.982–1.014] | 1.001 [0.750–1.978] | 1.001 [0.953–1.011] | 1.004 [0.640–1.984] |
| text1-paced | aarch64 | 25 | 0.998 [0.920–1.054] | 0.999 [0.963–1.045] | 0.996 [0.935–1.062] | 1.005 [0.963–1.056] |
| get1-serial | x86_64 | 10 | 0.998 [0.994–1.003] | 1.007 [0.993–1.015] | 0.999 [0.993–1.007] | 1.008 [0.999–1.030] |
| get1-serial | aarch64 | 10 | 1.003 [0.976–1.025] | 1.002 [0.972–1.023] | 0.997 [0.982–1.023] | 1.000 [0.942–1.020] |
| get1-train | x86_64 | 10 | 0.997 [0.989–1.001] | 0.996 [0.977–1.025] | 0.999 [0.987–1.003] | 0.994 [0.986–1.020] |
| get1-train | aarch64 | 10 | 1.000 [0.984–1.007] | 0.999 [0.983–1.009] | 0.999 [0.966–1.008] | 0.999 [0.961–1.009] |

| Counter | Control | Trial | Verdict |
| --- | ---: | ---: | --- |
| Warm HTTP/1.1 text, allocations and requested bytes (x86-64 and ARM64) | 5 / 1,403 B in the prior warmed meter | 4 / 1,354 B, no growth or live bytes at scope end | −1 allocation and −49 B; the literal header site is gone |
| TCP one and ten fields, allocations / requested bytes | 5 / 1,387 B; 5 / 1,841 B (paired local control) | 4 / 1,338 B; 4 / 1,792 B (hosted x86-64) | Passes the recorded trial ceilings: 4.1 calls; 1,346 / 1,802 B |
| TCP new / used idle live bytes | 2,833.960 / 3,353.520 B (paired local control) | Same in the local repeat; 2,834 / 3,354 B hosted x86-64 (rounded) | No measured growth; below 2,849 / 3,379 B ceilings |
| ARM64 text, instructions/reply, serial early → late | 9,710 → 9,709 | 8,940 → 8,937 | Pass, −8.0% late, both slopes lower |
| ARM64 text, instructions/reply, train early → late | 8,282 → 8,279 | 7,515 → 7,501 | Pass, −9.4% late, both slopes lower |

The two hosted [x86-64](https://github.com/mkusaka/ritsu/actions/runs/53290649515/job/165034079920)
and [ARM64](https://github.com/mkusaka/ritsu/actions/runs/53290649515/job/165034080445)
memory jobs agree in debug and optimized builds on the warmed site fixture.
The separate [x86-64 TCP counts job](https://github.com/mkusaka/ritsu/actions/runs/53290649515/job/165034304225)
reports one- and ten-field counts and the idle census. The timing artifacts
contain no allocation counters, and no hosted ARM64 ten-field or idle census
is claimed. Full Checks on the old tip did not pass: the x86-64 memory job
later failed in the standalone process-allocator Miri control, after the raw
HTTP observations passed. The local empty-train early instruction slope is
still unresolved; this hosted profile prices text only.

### Act

Adopt the fixed record ([decision 0676](../decisions.md#decisions)); keep the
handler and head reuse rejections and the static-body question separate.
Merge the noon train into the working branch. Preserve its separately
accepted listener reply-byte ceilings, and keep the already-recorded
four-call ceiling; do not rescore the hosted results with the listener screen's
later rules. The integrator qualifies the combined revision in the next train.

## Round 3, 2027-01-02

**Plan:** Measure fixed completions rather than time-window results: 32 warm batches, 8,192 measured replies/process, six alternating pairs.

**Do:** [Raw pairs](https://github.com/mkusaka/ritsu/blob/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b/perf/http1-allocations-local.csv).

**Check:** Control-only CPU spread was 69–492 µs per text reply; qualifying timing not recorded.

**Act:** Screen the exact literal change on hosted runners before merging.

## Round 2, 2027-01-02

**Plan:** Move from exact counts to the hosted screen peer in one local guest; keep the server CPU clock and peer limits.

**Do:** [Timing receipts](https://github.com/mkusaka/ritsu/blob/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b/docs/http1-allocations.md#local-results-and-disposition).

**Check:** Timing windows or peer validity failed; qualifying CPU/p99 not recorded.

**Act:** Use a fixed-completion run as a diagnostic, not a vote.

## Round 1, 2027-01-02

**Plan:** Use a packed literal for fixed Content-Type; compare the isolated change to metered `f8ac0e85` on stable 1.101.0.

**Do:** [Local counts](https://github.com/mkusaka/ritsu/blob/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b/docs/http1-allocations.md#local-results-and-disposition).

**Check:** One allocation and 49 requested B saved per fixed text reply, idle census unchanged.

**Act:** Carry only the literal into the hosted CPU/p99 screen.

Archived branch evidence: `origin/perf/h1-allocations` at [`c530ee09`](https://github.com/mkusaka/ritsu/commit/c530ee097ffb35ad79b5d363b818448f705db87a97f81266fadde50e3e17fb6b).
