# Performance, tool and lint trial board

| ID | Idea | Evidence | Cheapest refuting experiment and threshold | Stage and rounds | Latest result | Page | What follows |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `protocol-control-headroom` | Give closed clients more cores and isolate the paced client clock | Measured: x64 had one client core, ARM64 had two | Require exact replies, eight common rounds, at most 90% client CPU and 100 µs paced p99 launch lag; reject the planted losses | Calibrated; 1 round | 1 usable ARM64 paced WSS/download, 38 unfit; no candidate verdict | [Protocol control headroom](protocol-control-headroom.md) | [Controls-only replay](https://github.com/mkusaka/ritsu/actions/runs/53343721506) dispatched for the wired Stage 2 cell; defer unfit placements to wider hosts. |
