# Ritsu handoff · 29 Dec 2026

**Take over the unfinished work and continue implementation.** Act as the
Claude Code orchestrator in the Ritsu checkout. Read [AGENTS.md](AGENTS.md) and its
required project pages, then **read and follow [CONTRIBUTING.md](CONTRIBUTING.md)** before
choosing an approach. Check [docs/status.md](docs/status.md) against the live checkout.
Start the independent work below, review the changes, run the required
checks and integrate verified changes into main. Report what landed,
what failed and which decisions still need the owner.

## Start here

1. Run `git fetch origin` and `git worktree list`. In the original checkout,
   also run `python3 .tools/pi-lane.py status` to check local workers.
   The previous shard and swaps workers ended. Check for newer work before
   assigning replacements.
2. **Scheduler.** Read [docs/task-core.md](docs/task-core.md) and [docs/task-core-shards.md](docs/task-core-shards.md).
   Start from the experiment on handoff/20261229-shard (82ee2b5d) in a
   separate worktree. Check drift against main. Test whether fewer periodic
   lookout checks reduce light-load CPU for both bursts and single requests.
   Set the comparison rules first. Preserve help within about 1 ms and
   reject CPU savings that worsen p99. Keep the current default and defer
   paid 8/12-worker measurements until there is a credible CPU improvement.
3. **Callback ordering.** The 14 regression tests already landed through
   fd6c028a. Recount on Linux with those tests before updating the
   inventory. Keep both configurations in [docs/checking.md](docs/checking.md) separate.
4. **Nightly coverage.** The integrator can wire the draft runner from
   handoff/20261229-seeds (4dc71360) into `.github/workflows/deep-checks.yml`. Preserve the
   first seed and scale, check each target runs once and time all five parts.

The original measurement branches are archived locally in
`.tools/wt/shard/.tools/logs/shard/measurements.bundle`. The comparison
script is on handoff/20261229-diagnostics. The separate HPACK review ended
without a report. Follow [docs/plan.md](docs/plan.md) for driver dependencies.

## Why this matters

The owner wants lightweight M:N tasks, simple APIs, minimal unsafe code
and proofs on the same footing as tests. Beat Tokio on CPU, p99 and
throughput, including skew. Splitting event delivery improved some p99
results over the shared prototype but missed the CPU gate. See the
comparison table in [docs/task-core-shards.md](docs/task-core-shards.md) and [perf/task-core-shards.csv](perf/task-core-shards.csv).
The 3% parity allowance applies to the better reference for each metric.
Only the owner decides whether to replace the current runtime.

## Suggested skills and tools

Run headless pi workers in parallel in separate worktrees
(`openai-codex/gpt-6.3-astra`, low or medium). The original checkout has
local helpers `.tools/pi-brief.md` and `.tools/pi-lane.py`. Use `send` for
live workers and `more` for ended sessions. Check events, logs and Actions
at milestones.
Only the integrator updates main and [docs/status.md](docs/status.md). Follow the repository
checks before each push. Use the handoff skill at the next transfer.
Communicate in Japanese and write repository artifacts in English.
