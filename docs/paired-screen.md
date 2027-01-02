# A verdict for paired performance samples

**Adoption bar, set before the trials.** Compare against the same executable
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
measurement rules do not tune these criteria. B starts with reference-tool
probes; do not implement a generator until A's evidence supports adoption.

## A: tuning on planted samples

Run `cargo +stable test --locked -p hostpair --test power -- --nocapture`.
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
four run directories: it exits 1. Replay with `python3 -B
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

## Reference-tool probes

The pinned releases are Criterion 0.8.2, Tango 0.9.0, Divan 0.1.21 and
Gungraun 0.20.2 for the CPU-loop plants; oha 1.17.0, wrk2 at
`44a94c17d8e6a0bac8559b53da76848e430cb7a7`, and k6 2.4.0 for loopback HTTP.
Use the opt-in `paired-reference` input of Full Checks. It saves raw stdout,
exit codes, server arrival traces and a `/proc` busiest-thread CPU estimate
sampled separately from tool latency. These are single-host reference probes,
not multi-host power estimates. Counted-instruction loss and elapsed-time
loss are intentionally not treated as the same observation.

The crate's working name is `hostpair`; `roundverdict` and `trialverdict` are
alternatives. The crates.io API returned 404 for all three on 2027-01-02.
That verifies only that no listed crate occupied the names then; nothing is
published or reserved.
