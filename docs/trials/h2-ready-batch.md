# Repair ready-only HTTP/2 batching

- Board ID: `h2-ready-batch`; latest stage: Parked · counts pass, timing open.
- Rounds: 4; latest result: Exact counts pass on x86-64 and ARM64 in [run 53335934805](https://github.com/mkusaka/ritsu/actions/runs/53335934805).
- Next: Wait for the new core, then time the repaired batch before `h2-readv`.

## Round 4, 2027-01-03

**Plan:** Complete the split frame header in the wire page (`18be0870`), rather than change credit or table size. Keep the exact counts and run both architectures.

**Do:** [run 53335934805](https://github.com/mkusaka/ritsu/actions/runs/53335934805); three captures per arm on one free host per architecture; [Upload report](https://github.com/mkusaka/ritsu/blob/6cdb4734b9a3932c00af48a840d1c7312f4979a9f92ef0a50238971e582f9899/docs/http2-upload-2.md#next-upload-experiment-after-the-new-core-lands).

**Check:** Both architectures pass exact counts. Duplex 524,848 requested B per window, zero reallocations; timing not recorded.

**Act:** Park after the exact pass at `6cdb4734`; on the shipping core, time batching then try `h2-readv`. No limits changed.

## Round 3, 2027-01-03

**Plan:** Compare ready batching separately against the pinned base, with both ISAs and the unchanged duplex count gate.

**Do:** [run 53326911689](https://github.com/mkusaka/ritsu/actions/runs/53326911689); five hosts per architecture, Rust 1.101.0.

**Check:** Duplex added one reallocation and 16,393 B/window; ARM64 instruction/RMW observations were not stable.

**Act:** Remove the failing arm; attribute the split header before timing again.

## Round 2, 2027-01-02

**Plan:** Isolate bounded ready-only delivery from table growth and quiet-window changes; keep the 1 MiB grant.

**Do:** `8f4d2197`; [run 53300177220](https://github.com/mkusaka/ritsu/actions/runs/53300177220) on five hosts per architecture with stable 1.101.0; [Upload report](https://github.com/mkusaka/ritsu/blob/6cdb4734b9a3932c00af48a840d1c7312f4979a9f92ef0a50238971e582f9899/docs/http2-upload-2.md#ten-host-verdict).

**Check:** Upload CPU medians fell 15.5% clear and 5.1% TLS; p99 duplicate noise was too wide to qualify.

**Act:** Keep the batching arm isolated for a follow-up with an exact-cost guard.

## Round 1, 2027-01-02

**Plan:** Combine ready-page batching, demand-grown rows and releasing quiet windows; keep the 3% parked-memory and duplicate bars.

**Do:** [Six-host pilot](https://github.com/mkusaka/ritsu/blob/795bfbbca6b7bb297d385af94cd470db93876dae46a1cb702de3fb2b22a9b48c/docs/http2-repair.md#six-host-pilot-verdict); [run 53290346891](https://github.com/mkusaka/ritsu/actions/runs/53290346891) on stable 1.101.0.

**Check:** The bundle missed the incremental parked-stream RSS guard; no standalone batching timing verdict.

**Act:** Drop the combined candidate and isolate delivery from the two memory changes.

Archived branch evidence: `origin/perf/http2-upload-2` at [`6cdb4734`](https://github.com/mkusaka/ritsu/commit/6cdb4734b9a3932c00af48a840d1c7312f4979a9f92ef0a50238971e582f9899).
