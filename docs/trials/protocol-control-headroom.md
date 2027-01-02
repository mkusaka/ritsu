# Protocol control headroom on free Linux runners

Board ID: `protocol-control-headroom`.

## Plan

- **Hypothesis:** isolating client workers and the pacing clock will make some of the [39 open protocol cells](../task-core-swap-checks.md#controls-only-protocol-calibration) reusable without rebuilding the replacement. Most closed cells may still lack physical client cores on free runners.
- **Difference:** the earlier two-client and one-worker ARM64 scouts did not clear the required width. Retain one x64 or two ARM64 server workers and 16 lanes. Split closed clients across up to four or eight disjoint physical cores respectively; use distinct physical I/O and pacing cores for paced cells with the existing 175 µs lead. If the runner is narrower, report the closed sample as a scout, not a wide-placement pass. A missing dedicated pacer or missing original server width makes the cell unfit; no shared-core substitute.
- **Limits:** run ten rotated two-second samples with present, a fresh process of the same present binary, and Tokio. On every expected host keep at least eight common valid rounds: exact checked replies/connections, no wire or process error, busiest client core at most 90%, paced p99 launch lag at most 100 µs, and present/Tokio interquartile spread at most 10% of their medians for judged metrics. Present's repeat must stay within 0.90–1.10×. Planted +15% CPU/p99 and −15% checked rates must be rejected. Missing artifacts, escaped plants and the wrong topology leave the cell open; never pool narrower widths or treat a scout as replacement evidence.
- **Invariant and breaking schedule:** stop accepting at the same request/connection totals across arms, even with clients closing concurrently. A full client or late pickup must void a round, not count as a runtime loss. The untimed H1 smoke is the cheapest plumbing refuter; it cannot clear a timed cell.

## Do

Use the morning-base plumbing branch without any replacement code. Rust 1.101.0 on x64, 1.100.0 plus an executed atomic receipt on ARM64. Three independent free GitHub-hosted VMs per architecture run the closed and paced sets in one reservation; one additional VM per architecture repeats the paced set (eight jobs). The local `--controls --smoke --only h1/64/closed` checked four replies per process, 12 total, before hosted timing. Both Rust fixture tests passed, including the HTTP/2 close barrier. Compare closed and paced receipts separately with `perf/protocol_controls.py --revision SHA --arch ARCH --calibration-load LOAD ARTIFACTS`.

```sh
gh workflow run prototype.yml --ref chore/qualification-main -f protocol_work=calibrate -f 'groups=[]' -f checks=false -f rounds=10 -f arm_mode=qualifying
```

Hosted sweep: [53340383167](https://github.com/mkusaka/ritsu/actions/runs/53340383167),
checkout `cc7f1631`, dispatched once. The artifacts record the full checkout
and both compiler and runner receipts. Results have not been inspected.

## Check

| Measure and unit | Control | Trial | Duplicate spread | Verdict |
| --- | ---: | ---: | ---: | --- |
| 39 protocol/size/load cells | present and Tokio | same present executable, fresh process | pending | no timing verdict yet |

## Act

Keep the replacement gate open. Reuse only the placements that pass; if free capacity is insufficient, retain the missing cells and request an approved wider venue. Do not repeat the sweep or change limits based on this trial alone.
