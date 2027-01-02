# Profiling and profile assertions

```sh
python3 scripts/prof-assert.py workload --out target/profile-spawn spawn
```

```text
Self quality: 2044 samples; unresolved leaves 42 (2.05% samples, 2.05% weight); loss reported 0; limit 5%
Caller quality: inconclusive; 2044 broken, 2044 missing or broken stacks (includes captures without stacks)
kernel | cost-work 3926/3926 | 825,476,407 ns
   48.72% _raw_spin_unlock_irqrestore
```

Excerpt from a hosted ARM64 `spawn -- 200000` capture. The caller verdict
does not block the self ranking.

Interpretation for virtual machines: CPU-clock samples can pile up at
`_raw_spin_unlock_irqrestore` when interrupts are enabled again and a pending
sample is delivered. In these captures, read it as a marker of the kernel's
sleep and wake path, not evidence that the spinlock was contended. The sampled
address alone does not establish where the preceding CPU time was spent.

Use Python 3.11+, stable Cargo, and a **new** output directory. Choose
`--core proto-lazy` for the moving core. `cargo --bin NAME` builds another
Cargo binary; `run ./binary -- ARGS` profiles an existing executable.

- **Linux:** `perf.data` opens in `perf report -i FILE`. The default samples
  physical leaves without unwinding. Use `--call-graph dwarf` for caller
  questions. `--event cycles` probes hardware before falling back to
  CPU-clock alone (nanoseconds, not cycles). `perf evlist` detects silent
  event substitution. `perf-probes.txt` retains rejected probes.
- **macOS:** Samply 0.13.1 on `PATH` is the CPU-time fast path; open the file
  with `samply load` and keep its symbols sidecar. Otherwise open the `.trace`
  in Instruments. Mac privilege mode is unclassified. `--scheduler` adds
  Thread State Trace and is slow (26–42 s on hosted Macs). Linux probes BPF
  off-CPU and waker-side tracepoints separately. Unavailable is not zero.
- Keep native captures private unless reviewed. They may contain paths,
  arguments or scheduler activity from other processes.

## Rules and levels

`diff BASE HEAD --control SAME_A SAME_B` compares self shares from the same
host, workload, and event. Supply further duplicate pairs with repeated
`--control`. Different total work can change share without changing a
function's cost. `check PROFILE --rules FILE` evaluates JSON rules:

```json
[
  {"name":"cpu","kind":"share","symbol":"app::wake::*","max":5,"margin":1,"level":"warn"},
  {"name":"futex","kind":"below","parent":"app::wake","symbol":"*futex*","level":"allow"}
]
```

These are syntax examples, not calibrated limits. `share` requires 1,000
classified user-cycle samples and duplicate controls for that workload;
`margin` is in percentage points. `below` needs caller stacks and kernel
coverage; an observed path is not proof of absence on other executions.
Rules return `pass`, `over`, `not found`, or `inconclusive`. Sampled rules
use `allow` or `warn`; both always show unknown results. Override levels
with `--level [RULE=]LEVEL` or `PROF_ASSERT_LEVEL`; CLI wins over environment
and the rules file. For exact counters, `kind: count` imports a sourced
`--counts` receipt with a completed-operation denominator and can use `deny`.

## Criteria before collecting data

Self rankings, assertions and diffs require at most 5% unresolved leaves
by sample count and event weight. Caller rules separately require at most
5% unresolved or visibly broken stacks and cannot pass a negative claim
with incomplete stacks. Loss or an empty denominator is inconclusive for
both. Neither gate detects every silent unwind failure.

The [native workflow](../.github/workflows/prof-assert.yml) uses one hashed
binary on three hosted x86-64 runners. It collects nine within-host duplicate
pairs and nine pairs for each of 1%, 2%, 5%, and 10% extra loop iterations,
with alternating order. Require 1,000 usable classified samples per arm
and the planted leaf in both arms. Keep events separate. Take the maximum
duplicate spread and require all nine planted pairs above it to report a
smallest dose; count false alarms with each host held out. The target is
0/9 duplicate alarms and detection of the 10% dose, not a CI error-rate
estimate. Repeat separately on three hosted ARM64 runners if the probe
opens a sampling event and meets leaf quality; do not pool it with x86-64.
The planned user-only catalog required 1,000 good user samples per arm;
none qualified on the catalog host. The separate whole-process readout
requires 1,000 total samples and the same 5% leaf limit across both modes.
Those ranks are diagnostic, not cross-host winner claims.

## Evidence and tuning

Run `python3 scripts/test-prof-assert.py -v` for the planted and look-alike
corpus: unresolved leaves, broken callers, self regressions, differences
inside spread, and futexes below or beside the named caller.

The [first run](https://github.com/mkusaka/ritsu/actions/runs/53268546620)
found that Gungraun emitted Linux companion profiles, but had no Mac runner;
Samply handled the Mac fast path (2.09 s with policy enabled). On Linux,
Callgrind counted 70,002 more instructions for 1% extra loops and `strace`
stayed at 89 calls. The third host had only 444–488 samples per arm and
inline helpers hid the planted physical leaf. No share threshold qualified.

### Follow-up results

The [second run](https://github.com/mkusaka/ritsu/actions/runs/53278968750)
refused spawn caller stacks: 23.68% bad with 16 KiB DWARF (8.55 s), 22.54%
with 32 KiB (8.57 s), and 100% with frame pointers and shipped std (8.12 s).
LBR could not open. Two x86 hosts substituted task-clock; hosted Linux
ARM64 counted CPU-clock but rejected sampling, and its cycle capture had
99.28% bad stacks. The [Ubicloud timing pilot](https://github.com/mkusaka/ritsu/actions/runs/53274100993)
was not a perf acquisition run. See the [prior detailed trial report](https://github.com/mkusaka/ritsu/blob/6bc5882865dd39788f18951e402db3c7160f5c96640d8a1a3f4b7941617584f7/docs/prof-assert.md)
for the original tool comparisons and misses. With no call graph, the
[hosted ARM64 probe](https://github.com/mkusaka/ritsu/actions/runs/53287986068)
resolved 1,443/1,443 cycle leaves; named spawn resolved 2,002/2,044
CPU-clock leaves. Both correctly reported caller quality inconclusive.
The [ARM64 cohort](https://github.com/mkusaka/ritsu/actions/runs/53292721639)
is separate from x86-64. The x86-64 cohort cannot qualify: only 15 of 30
arms on host 1 met the sample gate (979–1,117 samples). On host 2 alone,
duplicate spread was 0.115 pp; the 1% plant moved +0.731 to +0.832 pp in
all three pairs. That is not a three-host margin.
The [performance guide](performance-guide.md)
puts self-share evidence alongside, not in place of, instruction and RMW counts.
