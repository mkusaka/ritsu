# Isolated HTTP/2 upload and memory pilot

The [first pilot](https://github.com/mkusaka/ritsu/blob/795bfbbc/docs/http2-repair.md#six-host-pilot-verdict)
showed faster uploads and lower idle RSS but missed the 3% guard for cleartext
incremental parked-stream RSS. Do not adopt the bundle. Start at `4297a1fc`;
compare every product commit with the old native subject, its immediate
parent, and both matched Hyper arms. The successive deltas add only delivery
batching, table growth, then quiet-buffer reclamation. Also include the original
bundle for the allocation/RSS attribution, not as the candidate or duplicate.

## Fixed criteria

- Use stable 1.101.0; require exact replies and at least five of six valid
  pairs per host. Keep the 500 µs p99 launch-lag and 80% peer-thread cuts.
  Use five free hosted machines per architecture, three peer workers, and
  duplicate final binaries. Do not infer server p99 when peer pacing fails.
- Target at most 20 ready-peer handler wakes, 20 driver signals, 20 grant
  writes and 136 positive reads/MiB; retain the single-page progress control
  and the 1 MiB receive grant. Compare uninstrumented CPU and p99 of the
  1 MiB upload in cleartext and TLS to native and both Hyper runtimes.
- Keep the 3% bar for other cells, including idle and incremental parked
  memory. Measure total held memory as additional evidence, not a new guard.
  Duplicate spread crossing the bound is inconclusive. Burst100 belongs to
  the dedicated gate while the hosted peer cannot meet the existing lag cut;
  the remaining quick cells retain their original scripts.

## Batching

Bounded ready-only delivery is the first arm: it does not change input-buffer
retention or reserve the protocol stream table differently. It keeps one
notification per reader for the ready batch, no waiting to fill a batch, and
keeps paired credit inside the output-selection limit. The original bundle's
17 wakes and 17 signals/MiB motivate this arm, not a standalone timing claim.

## Table growth

The second arm starts with four rows (480 B) and four order bytes, reaches
1,920 + 16 B at 16 streams and caps at 12,000 + 100 B at 100. Report the
current live classes at each depth. A previous size class returning to the
allocator is not a live table allocation; distinguish it from resident pages.
Admission continues to charge for the worst case.
