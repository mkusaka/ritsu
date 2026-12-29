# Can one busy client take every place?

## Rules fixed before the run

Use the [CPU protocol](overload.md#cpu-protocol-fixed-before-measurement),
including its calibration, phases, lag, accounting and void rules. One free
x64 job, one worker, in order: new, present, Tokio, scoped. No retries of
poor outcomes. The fourth arm is new with the same 64 runtime places and
two persistent, equal 32-task scopes, one per known client. The sum fits
without borrowing. Use `try_spawn`, not a waiting queue. Identification is
one array index, not authentication. Keep the same work iterations, 50/s
probe and per-arm capacity calibration. Trace the 32 flood submissions
before the first high probe and the probe itself from recorded samples
after drain, not by logging in the timed loop.

Primary question at 10 C: do all 1,000 probes finish, and does flood
goodput stay at least 90% of scoped C? Compare flood successes/s and mean
refused submit ns against unscoped new on the same host. Show the two
lower loads too. A single run cannot rank runtimes or set an HTTP limit.
Reproduce with `prototype.yml` on `ubuntu-24.04`, `groups=["overload"]`,
`hosts=[1]`, `checks=false`, `rounds=1`, `workers=1`, `only=fair`, or use
`--fair` instead of `--cpu` in the [local instructions](overload.md#reproducing-the-run).
