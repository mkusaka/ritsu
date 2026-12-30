# Lookout hold trial: criteria fixed before measurement

Compare 8 (control), 16 and 100 quiet 1 ms looks after a confirmed find. Keep the default at 8, the slow interval at 10 ms and the worker APIs unchanged. Only the trial binaries select a different hold. All three arms use the same retry and rest rules, so this comparison isolates hold length, not the other changes relative to the original adaptive trial. See [the 15 ms counterexample and rejected growth/doubling rules](lookout-schedules.md) and [the original screen and prior art](adaptive-lookout.md).

- On each of three free Ubuntu 24.04 hosts per architecture (x64 and ARM64), rotate the arms over eight paired rounds. Use official Rust 1.101.0, two workers and two server CPUs. Require at least three complete matched rounds per host; inspect each host median and range before comparing architectures. Retain the original first-stall, ordinary traffic and all-blocked I/O gates; this screen supplements them. In the first-stall cell, lengthen the quiet wait from 50 to 125 ms in every arm so even a carried 100-look hold expires.
- In the active-gap cell, keep one worker continuously awake between stalls and leave the other available to help. Report 9–30 ms and seeded 9–100 ms gaps separately. Require actual child-start p99 at most 3 ms in the 9–30 ms group on every host. The long gaps and the separate all-workers-rest cell are diagnostics, not a promise of a fast first stall. Report p50/p99/p99.9/max and missed help before the stall ends; include late children in the distribution. Retain per-attempt data. Each cohort logs a separate lasting seed followed by 500 fixed 4 ms stalls; report the seed separately. In the rest cell, sleep for a seeded 25–100 ms and sweep the phase on wake before queuing the child. An active gap keeps one owner in a running poll without movable work; keeping both workers busy would instead test busy-worker patrol. A missing child, an unexpected rest in the active cell or no observed rest in the rest cell invalidates the corresponding sample rather than filtering attempts out.
- For `single-5000-64` and `single-5000`, require light-load CPU/reply within 3% of hold 8 (matched replies/s within 1%, normal launch-lag and p99 gates). For a light timer-driven workload with one intended find per second, require process CPU per second within 5% of hold 8. Validate the actual find rate separately with counters. The rare-find fixture schedules a timer turn every 2 ms in a 20 s window, with a 15 ms stall once per second as part of that same workload. Reject CPU samples with missed help; check the counter sample saw roughly one confirmed find per second. No looks in settled idle. Check the repeated changed-turn witness separately: retries alone must not start, extend or repeatedly substitute for a hold.
- Run the two new cells without counters for latency and with counters separately for lookout looks/s, confirmed finds, retries and rests. Report the host range and missing or invalid samples, not just a pooled median. A breach needs review/repetition, not an architecture average. A passing screen does not adopt a new default.

The [budget proof](lookout-budget.md) tightened the shared cadence before measurement: only a slow look may buy a short confirmation, and a cold rearm needs at least 9 ms of rest for a short baseline. The hold values and measurement gates are unchanged. Compare arms on the same revision; do not pool trials from before and after the cadence change.

## Replay, not host timing

`python3 perf/lookout_replay.py` retains the old first/series baseline. In the new lasting-child replay the 9–30 ms p99 was 11/11/2 ms for holds 8/16/100 (rounded); at 9–100 ms it was 11/11/11 ms. On the earlier 0–7 ms series sweep, hold 9 now covers the 2 ms boundary; a first observation on the last tick of hold 8 can take 11 ms to confirm. The model assumes timely clocks, visible hints and immediate help, and counts delays past 4 ms without modeling what the next find would be after that child expires. No-find active load stayed at 100 looks/s; one find per second cost 108.1/115.3/190.9 looks/s. These counts are not CPU data.

`perf/lookout_schedules.rs` uses the production gate and cadence. Clearing on rest made a stall just after the empty rearm wait 11 ms even after a short rest. Carrying a hold aged on wake keeps that wait at 2 ms after 3 ms of rest for all three seeded holds, and after 25 ms for hold 100 only. After 100 ms all three are cold again. The gate still waits without a timer and signals on first departure; no stale hold is revived after a long idle. The model also reaches 64 changed-turn retries with no finds after 352 ms, versus 73 ms when each retry bought another fast tick. Outside a hold sustained retries alternate 10/1 ms (about 182 looks/s, previously up to 1,000). A lasting observation can still confirm within 11 virtual ms under the same sampling assumptions, even when its first observation uses the last held tick or a short confirmation.

## Commands for the integrator

After integrated correctness checks have passed on the published ref, dispatch the measurement-only screens below. Each host also runs the native service and settled-idle tests for the selected holds on host 1. `github-arm64` bypasses the repository's paid ARM runner override; `ubuntu-24.04` is GitHub-hosted x64. Run one screen at a time. Inspect the `any.csv` by host and use the per-round logs for attempts and instrumented counts. The duplicate `@w2` label is another run of hold 8; a CPU ratio outside 0.97–1.03 versus hold 8 on any host makes the light-load comparison inconclusive.

```bash
hold_screen() {
  gh workflow run prototype.yml --repo mkusaka/ritsu --ref "$INTEGRATED_REF" \
    -f runner="$1" -f groups='["any"]' -f hosts='[1,2,3]' \
    -f checks=false -f rounds=8 -f workers=2 -f window=10000 \
    -f runtimes=proto-lazy,proto-lazy-adaptive,proto-lazy-adaptive@w2,proto-lazy-adaptive-h16,proto-lazy-adaptive-h100 \
    -f only='single-5000-64|single-5000|blocked-worker-(first|series|active|rest)|lookout-rare'
}
hold_screen ubuntu-24.04
# After the x64 screen finishes:
# hold_screen github-arm64
```

For correctness jobs deferred off the shared Mac, first run the integrated Checks workflow (`ci.yml`) and request the existing adaptive prototype checks with `prototype.yml`, `groups=[]`, `checks=true`, `runtimes=proto-lazy,proto-lazy-adaptive`; these are not the hold timings. The new cells use the count-only builds to verify actual rest and find activity; the latency and CPU sample binaries do not enable counters.
