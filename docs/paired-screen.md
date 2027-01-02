# Paired verdict trial: keep the existing judges

**The standalone judge was dropped.** It could not replace two consumers
without changing which results pass, fail, or stay open. The historical
results below stand. Use oha and the existing TCP load client rather than
building a new generator.

## Adoption bar

**Set before the trials.** Compare against the same executable
run twice, not against the noise of an unrelated host. Keep workload and build
identity in the collector; the judge must receive those identities and know
which host and round each result belongs to. A positive result from this pilot
would justify a stand-alone tool, not a change to any live gate.

| Screen | Quality bar |
| --- | --- |
| A: paired verdicts | Plan 10 hosts and 10 rounds, rotating A/A-repeat/B within each host. Require at least 8 complete, valid rounds and 9 qualified hosts for a pass. Compare each candidate round to the geometric mean of the controls (lower is better, or invert for higher-is-better metrics); default budget +2% worse. Disqualify a host if over 20% of its matches have same-binary controls more than 3% apart, even where differences cancel in the median. Require at least three quarters of matched rounds on the same side of the budget to give that host a vote. Require independently replicated evidence before calling a loss: the winning count must have a one-sided binomial tail at most 5% under fair votes over *all planned hosts* (9 of 10). Evaluate loss before pass coverage. Missing data cannot give votes or erase a loss already meeting this bar. Print every expected host's missing, invalid and matched rounds, duplicate disagreement and verdict. Pass only when at least 90% of hosts vote clean and no host votes loss. Conflicting or underpowered results are inconclusive; malformed or conflicting input records are invalid. |
| A: power and cost | In 200 fixed-seed trials for each synthetic case, target 0 false passes under the +15% loss or deliberate invalidity, at least 90% loss calls at +3%, at least 99% at +15%, and at most 1% false losses at equal cost. An unstable or saturated cohort must produce no clean verdict. An established loss must survive an absent tenth host. Report qualifying host counts, false passes/losses and analysis time while tuning; also report inconclusive separately (it is not evidence of a pass). Synthetic power is not a guarantee for other noise distributions. |
| B: independently paced generator | Test 200 requests/s and a 100 ms server stall, followed by the same workload with the client deprived of CPU. Offered slots must be scheduled independently of response completion. Report latency from each slot's planned time, including the backlog after the stall; in a quiet control, require at least 99% of the offered count, no wrong/missing replies, launch p99 at most 1 ms and busiest-thread CPU under 85% of its wall window. Delays caused by unavailable server capacity belong to measured service, not hidden by a shifted schedule. Late client dispatch, saturated thread CPU, or an unaccounted slot must prevent a clean result; distinguish them from server failures. Keep client/server on different CPUs where possible. |

The A fixture uses paired host-level jitter, a common slow host state and
separately planted opposite shifts in the duplicate controls. Both sides of the
2% budget are exercised; +3% is a detection point, not a decision boundary.
A legacy attempt-1 replay is a separate experiment; its different limits and
measurement rules do not tune these criteria. B stopped after the
reference-tool probes.

## A: tuning on planted samples

Reproduce at the [trial revision `dee0d930`](https://github.com/mkusaka/ritsu/tree/dee0d930eccc1b69f337265922e8188a13ac8b5c74821b7d98efc04ebda2547b/crates/hostpair)
with `cargo +stable test --locked -p hostpair --test power -- --nocapture`.
For each of eight cases, 200 fixed-seed screens vary host speed by ±40%,
shared round jitter by ±1%, switching round state by +25%, and independent A/B
noise. Candidate bias is ±0.3% by host, ±0.8% by round; duplicate noise is
±0.4%. The wide-noise control multiplies these last three terms by four.
Bimodal controls alternate between 1.10× and its reciprocal. The saturated
fixture explicitly rejects three candidate rounds per host. This is a
calibration model, not observed hosted-runner noise.

| Round | False passes on saturation / bimodal (each out of 200) | False losses on equal | Loss calls at +3% / +15% | Smallest hosts at ≥90% (+3%) | Analysis ms per 200 (+3%) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Pooled arms without host or round checks | 200 / 200 | 0 | 200 / 200 | Not an independent-host rule | 1.95 |
| Matched rounds with only one independent control, ablation | 0 / 200 | 0 | 197 / 200 | Not swept | 10.66 |
| Matched rounds, duplicate agreement and planned-host votes | 0 / 0 | 0 | 199 / 200 | 5 (196/200); 10 planned for the main screen | 10.38 |

Those times are from the debug test on stable 1.101.0 on a shared arm64 Mac,
excluding process, synthetic data generation and toolchain startup. A +15%
loss with the tenth host missing still lost 200/200 times. One bimodal host
was excluded without hiding the other nine clean hosts (200 passes). Under
wide noise, all 200 +3% cases were inconclusive; adding an arbitrarily large
requirement for the candidate to win does not recover power. At 5–10 hosts
in the narrow-noise sweep, the loss calls were 196, 194, 191, 199, 199 and 199
respectively. The non-monotone counts follow the discrete vote threshold.

A `hostpair` pass means this comparison had adequate matched evidence; it
is not a bound on unobserved hosts. The vote calculation assumes independent
hosts; shared load, mislabelled builds, coordinated round order and a biased
collector are not excluded by the input format. The 5% nominal sign tail is
per metric, not a multiple-comparison correction. The executable identity
and the reason for saturation or a late launch must be supplied by the caller.

## Attempt 1: no retroactive verdict

Downloaded the 40 artifacts (four files each) from the four raw runs linked
in [the Attempt 1 report](task-core-swap-checks.md#stage-1-attempt-1-no-replacement).
Run the original `perf/replacement_judge.py` at `a7e91fa6` against those
four run directories: it exits 1. At trial revision `dee0d930`, replay with `python3 -B
crates/hostpair/trials/replay.py ARCHIVED_PERF HOSTPAIR RUN_DIR...`.
The adapter reuses original artifact provenance and row-validity checks and
maps the two historical controls into separate comparisons. Historic rate
bounds retain their exact reciprocal in cost units.

| Comparisons | Original | Strict replay | Difference |
| --- | --- | --- | --- |
| x86-64 light CPU and mandatory single-arrival p99 | 9 pass, 1 miss | 10 inconclusive | No same-config duplicate. This includes the 64-connection single p99 miss against present. |
| ARM64 light CPU and mandatory single-arrival p99 | 6 pass, 4 miss | 10 inconclusive | No same-config duplicate. The two burst CPU cells each missed against both controls. |
| x86-64 depth CPU, p99 and rate against each control | 12 pass | 12 inconclusive | The extra `@h32` arm has the same binary but changes `PROTO_HAUL`; it is not A/A. |
| ARM64 depth CPU, p99 and rate against each control | 12 no verdict | 12 inconclusive | Same `@h32` limitation, plus the original client-headroom failures. |

Totals across the 44 comparisons: 0 strict matches, 3,329 missing rounds,
1,071 explicitly rejected rounds (a rejection takes precedence over a missing
record), and no strict passes. No historical loss is withdrawn. Do not use
this replay to promote the crate into a gate: collect a genuine same-config
repeat and permit the old and new judges to disagree until understood.

## Consumer replay: no safe replacement

Compared four judges, without changing their thresholds or the moving-core
judge. For replacement, a new result must preserve any established loss,
apply the original pass coverage, and reduce the total code after deleting
the old readers. A stricter result must have a reason that applies to the
original experiment, not merely reject its intended design.

The exact replay used the archived executable digests and host rosters.
`Invalid` below is the Rust trial rejecting input; it does **not** invalidate
an archived verdict. The final HTTP and WebSocket runs used A/A/B/B at the
**revision** level. The two builds deliberately use different paths and
layouts: `present` and `present2` had different SHA-256s in all **500**
artifacts. The older HTTP runs and the native H2 rehearsal did repeat an
unchanged binary. Readiness shipped only two arms. Those exact archives
have three hosts per architecture; `hostpair` requires at least five and
does not combine architectures.

| Judge and archive | Original result | Exact trial replay | Why every exact result differs | Revision-only diagnostic (pass / inconclusive) |
| --- | --- | --- | --- | ---: |
| HTTP/1 calibration [53091914667](https://github.com/mkusaka/ritsu/actions/runs/53091914667) | 36 pass (0) | 36 invalid (3) | Rebuilt controls, not the same executable | 9 / 27 |
| HTTP/1 candidate [53091915366](https://github.com/mkusaka/ritsu/actions/runs/53091915366) | 36 pass (0) | 36 invalid (3) | Rebuilt controls | 9 / 27 |
| HTTP/2 request-cost calibration [53006330866](https://github.com/mkusaka/ritsu/actions/runs/53006330866) + [53035291810](https://github.com/mkusaka/ritsu/actions/runs/53035291810) | 30 pass (0) | 30 invalid (3) | Rebuilt controls | 8 / 22 |
| HTTP/2 request-cost candidate [53044209220](https://github.com/mkusaka/ritsu/actions/runs/53044209220) + [53089023203](https://github.com/mkusaka/ritsu/actions/runs/53089023203) | 30 pass (0) | 30 invalid (3) | Rebuilt controls | 6 / 24 |
| WebSocket calibration [53089023210](https://github.com/mkusaka/ritsu/actions/runs/53089023210) | 15 pass (0) | 15 invalid (3) | Rebuilt controls | 1 / 14 |
| WebSocket miss [53121573351](https://github.com/mkusaka/ritsu/actions/runs/53121573351) | 14 pass, 1 miss (1) | 15 invalid (3) | Rebuilt controls; the original single-host veto still stands | 1 / 14, including the miss |
| WebSocket integration calibration [53139430200](https://github.com/mkusaka/ritsu/actions/runs/53139430200) | 15 pass (0) | 15 invalid (3) | Rebuilt controls | 1 / 14 |
| WebSocket repaired [53148212025](https://github.com/mkusaka/ritsu/actions/runs/53148212025) | 15 pass (0) | 15 invalid (3) | Rebuilt controls | 1 / 14 |
| Earlier HTTP/1 screen [52976760335](https://github.com/mkusaka/ritsu/actions/runs/52976760335) | 33 pass, 2 miss, 1 undecided (1) | 36 invalid (3) | Real repeat of `present`, but only three hosts per architecture | — |
| Earlier HTTP/2 screen [52976756504](https://github.com/mkusaka/ritsu/actions/runs/52976756504) | 26 pass, 2 miss, 2 undecided (1) | 30 invalid (3) | Real repeat, same host-count limit | — |
| Paired readiness [52795358973](https://github.com/mkusaka/ritsu/actions/runs/52795358973) | Both architectures mixed; no qualifying verdict | 60 diagnostic comparisons invalid (3) | Three hosts per architecture, no repeat, and original policy also requires a reproducible gain | — |
| Native HTTP/2 promotion-gate rehearsal [53262806275](https://github.com/mkusaka/ritsu/actions/runs/53262806275) | Rehearsal only (0); all four transport/architecture plants found CPU and p99 losses on 3/3 hosts | 408 diagnostic comparisons invalid (3) | Three hosts per architecture, even with the real repeat; 64 memory comparisons also lack a repeat and the dedicated memory bound is additive | — |

The table covers all 726 replay comparisons. Readiness has one original
verdict per architecture; the 60 rows projected for the trial are its
diagnostic metrics. The HTTP/2 rehearsal has no adoption verdict to match.
The later attribution-only jobs on `perf/http2-gate` are not another
promotion-gate matrix, and no dedicated release run was used.

For the last column only, label the two rebuilt controls with the same
revision and use the geometric mean of the two candidate builds in each
complete round. Preserve the existing CPU and launch-lag exclusions and the
metric budget (reciprocal for rate). This is a sensitivity probe, **not** a
claim of same-binary provenance. The 155 original passes that become
inconclusive miss the clean-vote quorum: 153 have at least one noisy host,
60 have an incomplete host and 19 have split round votes (overlapping counts).
The same probe turns the WebSocket fragment p99 miss into inconclusive: the
old x86-64 host maximum was 1.397 against a 1.20 veto despite a 1.005 median;
the new vote rule has no worst-host cap. On this cell it found no loss votes
and only one clean vote across both architectures. That is not merely a
stricter gate. The earlier misses were HTTP/1 CPU at `get1-paced`
and `post1k-paced`, and HTTP/2 `post16k-paced` p99 and `reply1k-paced` CPU.
The original failed screens still exit 1.

To reproduce, download each linked run into its own directory. Use
`perf/http1_screen.py judge` (add `--h2` for HTTP/2) or
`perf/ws_screen.py judge` on `*/samples.csv`, keeping the linked continuation
files in the same invocation and using the cases from those receipts. The two
earlier HTTP runs use judge revision `47fe71a6`; use `perf/paired_readiness.py
report` for readiness and `perf/h2_gate.py judge` at `573e7c92` for `*/gate/samples.csv`.
Build the CLI at the pinned trial revision above. For each case, metric and
architecture, feed `host<TAB>round<TAB>arm<TAB>digest<TAB>value` with one-based
host and round IDs, and flag refused samples as `!peer-limit`. In the final
screens use `present`, `present2` and the two-candidate projection for `a`,
`repeat` and `b`, retaining both control digests in the exact run. Use the
planned host roster for each cell, including intended repeated runs as
separate hosts. For the earlier HTTP runs, use `present`, `duplicate` and
`candidate`; for readiness use `control` and `trial` without a fake repeat;
for the promotion rehearsal use `h2`, `duplicate` and each reported peer arm.
All three-host trials refuse the roster before reading values. For higher-is-
better metrics use `100 * (1 / rate_floor - 1)` as the cost budget.

Retrofitting the archive-specific rules into Rust would keep the collectors
and add duplication: the HTTP and WebSocket verdict sections together are
147 lines (including CSV loading), against 357 lines for the trial library and
command before adapters. Keep the current gates; a future consolidation can
first share identical Python parsing and pairing without combining policies.

## Reference-tool probes

The pinned releases are Criterion 0.8.2, Tango 0.9.0, Divan 0.1.21 and
Gungraun 0.20.2 for the CPU-loop plants; oha 1.17.0, wrk2 at
`44a94c17d8e6a0bac8559b53da76848e430cb7a7`, and k6 2.4.0 for loopback HTTP.
The archived `paired-reference` input on the trial revision saved raw stdout,
exit codes, server arrival traces and a `/proc` busiest-thread CPU estimate
sampled separately from tool latency. The runner and its reference harness
have been removed from the current tree. These are single-host reference probes,
not multi-host power estimates. Counted-instruction loss and elapsed-time
loss are intentionally not treated as the same observation.

### A: native microbenchmark controls

[Raw outputs](https://github.com/mkusaka/ritsu/actions/runs/53275028048),
Linux x86-64, AMD EPYC 9454P, stable 1.101.0. Each plant increased loop
iterations in an otherwise identical binary. Bimodal means 32 operations at
85% work followed by 32 at 115%; a hasty average can hide that state change.
Times below include command overhead but not the initial dependency build.

| Tool | Equal, +3%, +15% | Bimodal state | Exit and time |
| --- | --- | --- | --- |
| Criterion 0.8.2 | +0.14%, +3.07%, +15.03%; both losses reported | −0.01%, no change; does not refuse a fluctuating host | 0 even with regressions, 5.82 s for comparison |
| Tango 0.9.0 | +0.53%, +2.67%, +13.29%; both losses significant with native interleaving | −0.11%, not significant, not a host-quality verdict | 1 for the mixed suite with regressions, 4.36 s |
| Divan 0.1.21 | 537.9 / 552.9 / 617.9 ns medians; useful measurements, not verdicts | 451.6 ns fastest, 591.8 ns median and 543.5 ns mean; does not classify the host | 0, 1.85 s for all six plants |
| Gungraun 0.20.2 | 7,011 / 7,221 / 8,061 instructions; both losses fail the 2% limit | Separate forced states give −14.98% and +14.98%; it reports each state, not their disagreement | 0 equal/fast, 3 for each loss/slow, about 0.34 s per comparison |

These are useful instruments, not failed microbenchmark tools. None of the
native comparisons was given permission to treat a missing host as a pass;
none has the tested input contract for planned hosts, invalid rounds and two
same-binary controls. Use them as measurement references; use a separate
judge only when that evidence is collected.

### B: native loopback controls

[Raw outputs and arrival traces](https://github.com/mkusaka/ritsu/actions/runs/53275028048),
second Linux x86-64 EPYC 9454P runner, on separate CPU affinities. The 200/s
plants were a 100 ms shared server stall and, separately, a 150 ms suspension
of only the client. wrk2 ran 16 s, placing the plants after its calibration;
oha and k6 ran about 6 s. Each utility also tried 50,000/s on one client CPU.
For a known client-side CPU plant, Lua and JavaScript did 10 ms of work before
dispatch. oha has no equivalent script hook. All utility invocations exited
0; the CPU and gap readings are independent observations, not tool verdicts.

| Tool | p99 at 200/s: quiet → server stall | 150 ms late client | Client bottleneck and refusal |
| --- | --- | --- | --- |
| oha 1.17.0 with `--latency-correction` | 0.99 → 46.68 ms; 1,200 arrivals in both | 155 ms gap at server, still 1,200 arrivals, p99 only 1.57 ms and maximum 5.07 ms | 49,984/s and 77.0% busiest thread at high demand, not a proved CPU ceiling; 15 deadline aborts were reported even though summary success rate was 1. No native CPU/lag refusal. |
| wrk2 at `44a94c17` | 2.17 → 41.98 ms; 3,201 completed in both | 155 ms gap, p99 103.29 ms; corrected latency includes the outage but does not identify the client | Client burn: 99.8% busiest thread, 1,581 completed at 98.7/s, p99 9.84 s; still exit 0. High demand without burn reached 49,881/s at 66.8% busiest thread, so do not label that run CPU-bound. |
| k6 2.4.0, constant arrival rate | 1.62 → 41.58 ms; five dropped iterations in the stall run | 151 ms gap, 16 drops, HTTP p99 1.81 ms; request timing does not time an iteration that never started | At high demand: 95.2% busiest thread, 74,550 replies and 225,451 drops. The 10 ms client work plant gave 657 replies and 544 drops at 75.7% busiest thread. Drops can be a threshold, but alone cannot distinguish server backlog from a slow load generator. |

All three exposed the real server stall. Only wrk2's corrected p99 exposed
the planted late-client interval at p99, and it treated the interval as part
of latency rather than generator invalidity. oha's scheduled-time correction
helped on the stalled server, but the late-client run demonstrates that its
reported correction did not preserve the pre-suspension schedule in this
configuration. The server counts and gaps are a cross-check, not per-request
launch timestamps; oha and wrk2 did not independently verify response bodies
in this probe. No tool met B without additional instrumentation and refusal
logic. Retain oha for general HTTP loads and the [existing TCP client](../perf/multicore/client.rs)
when the workload needs pace and busiest-thread headroom together; B was dropped.

The trial used `hostpair`, with `roundverdict` and `trialverdict` considered.
The crates.io API returned 404 for all three on 2027-01-02. Nothing was
published or reserved.
