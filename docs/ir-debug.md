# Explain a release function

```text
$ python3 scripts/ir-debug.py ritsu-core-proto::runtime::Signal::wake_by_ref
<ritsu_core_proto::runtime::Signal as alloc::task::Wake>::wake_by_ref
3 asm instructions; calls left (IR): 1; 0 alloc; 0 atomic; 0 lock; 0 panic edge; 0 copy; 0 indirect/dyn?
call: <ritsu_core_proto::park::Parker>::unpark [not inlined: too costly to inline (cost=395, threshold=250)] @ crates/ritsu-core-proto/src/runtime.rs:2138
```

Start with the costgate or `same-code.sh` hint. Add `--against REV` for
worktree-minus-commit changes, `--view ir` for annotated LLVM and a code diff,
or `--view asm`, `--view mir`, or `--view remarks` for the other compiler
records. Select the actual workload with `-p`, `--test`, `--bin`, `--example`,
`--manifest-path`, `--features`, `--target`, `--profile`, and `--toolchain` as
needed. `--list [FILTER]` lists emitted names; use a quoted exact name to
pick a monomorphization. Missing or ambiguous bodies are reported, not guessed.

## What it answered

- **The 1,296-byte state.** Run `python3 scripts/ir-debug.py -p ritsu-core-proto --test process ritsu-core-proto::process::Child::wait_with_output`.
  At `crates/ritsu/src/process.rs:718`, `Suspend0` holds the 288 B child and
  the 1,008 B awaited future. The compiled future is **1,312 B** including
  discriminant/alignment, not 1,296 B, and its poll body contains no allocation.
  The present core (`-p ritsu --test process --features process`, `ritsu::process::Child::wait_with_output`)
  holds 384 B + 1,664 B at the same await, for **2,064 B** total. A real Box
  appears in `cost_work::setup --view ir`: its 3,296 B allocation traces to
  `runtime.rs:584` on the present core; the 3,264 B allocation on the moving
  core traces to the large-future branch at `task.rs:317`. For those two
  sites use `--manifest-path perf/connmem/Cargo.toml --bin cost-work --no-default-features --features cost-map`.
- **Which line paid.** `ritsu::executor::Signal::transition` exposes the
  `Arc` increment through `atomic.rs` and `arc.rs` to `executor.rs:219`,
  and the lock/poison branch at `executor.rs:214`. In the same workload as
  above, `cost_work::native::<ritsu::io::TcpStream>` and
  `cost_work::native::<ritsu_core_proto::net::TcpStream>` expose the 72 B and
  856 B copies respectively (`cost_work.rs:224` and `:243`) and the surviving
  indirect call through the std I/O error path. Read arrows from the leaf
  to its outer call site; an indirect call is not necessarily a trait object.
- **What changed.** Add `--against '6986c5a2^' --view ir` to
  `ritsu::executor::Queue::enqueue`: the new body has a mutex-guard drop on
  the unwind path. `ritsu-core-proto::park::Parker::park --against '613b7df6^' --view ir`
  exposes the token-clear store moving earlier, without address/register churn.
  Both cores returned `no changes` on a separately rebuilt identical commit.

## Tool screen and limits

| Tried against those questions | What was missing |
| --- | --- |
| `cargo-show-asm` 0.2.65 (`transition`, `alarm`, `wait_with_output`) | A short query listed the signal body amid generic drop glue; the library had no standalone alarm or process future. Raw source/asm did not summarize costs or compare revisions. |
| `cargo-llvm-lines` 0.4.48 (the two libraries) | Counted 159 IR lines for the present signal transition, without telling which were atomics, stack-state fields or remaining calls. |
| Stable `--emit=mir,llvm-ir,asm`; nightly `-Z print-type-sizes` | MIR showed the await/state machine; the nightly layout report exposed the 1,296 B variant; only optimized IR exposed the atomic and copy with inline debug locations. The three raw views did not join those facts or normalize a pair. |
| LLVM `-C remark=inline` and nightly `-Z remark-dir` | Reported refusal reasons, but even one native library wrote megabytes of remarks, including other monomorphizations and successful inlines. |
| Twiggy 0.8.0 `top cost-work`; Samply 0.13.1 asm endpoint | Twiggy returned zero size rows for the Mach-O. Samply decoded a 0x338-byte signal transition from the sample's matching binary, with addresses and operands, not future layout or a revision diff. |
| Local Compiler Explorer-style `llvm-objdump --source --line-numbers` with the matching dSYM | Interleaved real workload lines with machine instructions; no compact inline attribution, state layout or missed-inline reasons. No source upload was needed. |

The bar was three real questions on both cores in <60 s warm, five planted
costs with the right outer line, and empty rebuilt-duplicate diffs. On Apple
M1 Max, stable Rust 1.101.0/LLVM 23.1.8 at base `92242e46`, three post-build
passes of the process, source and history queries took 0.47–1.55 s per command
under concurrent builds. Workload queries took 2.32–4.82 s in separate trials.
`python3 scripts/test-ir-debug.py` reproduces the five sites, ambiguity and
independent IR/asm duplicates. The warm path uses Cargo freshness, a per-CGU
symbol/offset index, and reads the selected module's metadata instead of
redisassembling a binary or rebuilding a workspace on every query.

This is an on-demand witness, not a new cost gate. It adds debug metadata to
the selected release recipe; it is not the measured linked binary or a
runtime count. Only emitted bodies/locations are visible; backend-lowered
copies or atomics, arbitrary indirect targets, and LTO/linker changes may
need linked disassembly. Source diffs compare net static sites (copies ≥64 B
or unknown size); inspect IR for work that moves or has unchanged counts.
The normalized ASM diff keeps operands and ABI roles where possible, but
is not an equivalence checker. The cache is `target/ir-debug/`; cold workload
builds can take minutes. Comparing a revision builds its Cargo code: use
trusted revisions only.
