# Explain a release function

```text
$ python3 scripts/ir-debug.py ritsu-core-proto::runtime::Signal::wake_by_ref
ritsu-core-proto::runtime::Signal::wake_by_ref: found
3 asm instructions; calls left (IR): 1; 0 alloc; 0 atomic; 0 lock; 0 panic edge; 0 copy; 0 indirect/dyn? [release LLVM IR / asm]
callees: 1× <ritsu_core_proto::park::Parker>::unpark [release LLVM IR]
…
call: unpark [too costly to inline (cost=395, threshold=250)] @ crates/ritsu-core-proto/src/runtime.rs:2138:16 [release LLVM IR / inline remarks]
```

Start with the costgate or `same-code.sh` hint. Add `--against REV` for
worktree-minus-commit changes, `--view ir` for annotated LLVM and a code diff,
or `--view asm`, `--view mir`, or `--view remarks` for the other compiler
records. Select the actual workload with `-p`, `--test`, `--bin`, `--example`,
`--manifest-path`, `--features`, `--target`, `--profile`, and `--toolchain` as
needed. `--list [FILTER]` lists emitted names; use a quoted exact name to
pick a monomorphization. Missing or ambiguous bodies are reported, not guessed. An
absent body can still have an `inline body` witness naming the optimized
owner and its inline chain. This does not turn the missing body into a pass.
A revision comparison may suggest new names but does not prove a rename. Pass several selectors
at once; use `-p` or a workload selector for short or exact mangled names.
Without an explicit build selector, package-qualified names and source paths
under a package select that library. For shared files (e.g. the moving core
includes `crates/ritsu/src/process.rs`), explicitly select the consuming target.

## Source selections

```sh
python3 scripts/ir-debug.py -p ritsu-core-proto --test process crates/ritsu/src/process.rs:718
python3 scripts/ir-debug.py --changed HEAD -p ritsu --view ir
printf '%s\n' '["crates/ritsu/src/executor.rs:214:36-219:40","ritsu::executor::Signal::transition"]' |
  python3 scripts/ir-debug.py --json --input-json -
```

Selectors are `FILE:LINE`, `FILE:LINE-LINE`, `FILE:LINE:COL`, and
`FILE:LINE:COL-LINE:COL`. Positions are **1-based, end inclusive**, with columns
as rustc counts them (not zero-based editor offsets). `--changed REV` uses the
new side of Git's zero-context diff against the working tree, including staged
and unstaged tracked `.rs` edits, not deleted or untracked lines.

A selection includes only optimized LLVM instructions whose recorded point or
any inline call point matches; their enclosing release bodies are named, and
unselected instructions are summarized once per body. `--view ir` shows the
actual matching LLVM instructions, not the whole function. An inline chain is
leaf first. Rust normally retains local macro definitions; a selection that
contains an invocation such as `boxed!(x)` uses a separate capture with
collapsed locations. For a point inside a macro call or an indirect expansion,
force the invocation view with `--macro-call-sites`. These are two compiler
readouts, not a synthesized mapping between macro tokens.

A missing source file or invalid position is **not found**. An existing source
position with no attributable instructions is **found**, with a separate
coverage fact. Blank/comment selections have no code of their own; a generic
without an attributed instance may need another workload. For other empty
selections, LLVM generally cannot distinguish optimized away, not instantiated,
and a dropped or merged location. A missing column at a column boundary is
counted but not selected. When the range covers an await line, debug types name
the suspension variant and its stored fields. For an arbitrary expression,
LLVM is not a source-to-live-state map: the readout lists available states and
says when it cannot tie the expression to one of them.

## Agent output and provenance

Default output has a single global page of 11 facts, discards no facts silently,
and ends with the next command. `--view facts` shows full facts, `--view ir`
shows compiler instructions, and `--offset N` resumes a page. The filter in
`--list [FILTER]` is a substring; names suggested after an ambiguous lookup
include an exact selector. Exit status is 0 for found (including valid empty
ranges), 3 for not found, 4 for ambiguous, 5 for a failed or unavailable build,
and 2 for invalid CLI input. Mixed requests use the largest status; individual
statuses remain in JSON. `--input-json FILE` (or `-` for stdin) accepts an array
of the same selector strings as positional arguments.

`--json` returns this version 1 envelope (field names do not depend on view):

```json
{"version":1,"results":[{"query":"app::run","status":"found","facts":[{"kind":"body","source":"release LLVM IR / asm","text":"…","data":{"name":"app::run","symbol":"_R…","asm_instructions":3,"counts":{"call":1}}}],"omitted":0}],"omitted":0,"omitted_queries":0,"next":"python3 scripts/ir-debug.py …"}
```

`status` is `found`, `not_found`, `ambiguous`, or `build_failed`. Every fact has
`kind`, `source`, `text`, and `data`; text is the compact rendering, not an API
for parsing values. `omitted` counts facts outside the current page, including
prior pages; `omitted_queries` counts selectors not shown at all. Detail pages
are capped at 100 facts. In `data`, the keys are determined by `kind`:

| `kind` | `data` fields and source |
| --- | --- |
| `body`, `instance` | `name`, `symbol`, nullable `asm_instructions`; `body` adds `counts` (map from recognized LLVM cost kind to static site count). Instance size is instruction count, not a linked byte size. |
| `inline body` | `name`, `symbol` of the enclosing body, and `location` (the leaf-to-owner chain). The queried function has no standalone body in this build. |
| `callers`, `callees` | `name`, `symbol`, `count` (direct call/invoke sites in captured IR, one hop; no indirect, inlined-away or link-only edges). |
| `site` | `cost`, `detail`, `location` (inline chain), nullable `reason` (matching missed-inline remark). |
| `future`, `state` | `future`: `name`, `bytes`. `state`: `state`, `location`, `extent_bytes`, `fields` (list of `name`, `bytes`, `offset`), nullable `await_line_match`. LLVM type layout, not sampled memory. |
| `range body`, `instruction` | `range body`: `name`, `symbol`, `cgu`, `selected`, `rest` (map of unselected IR instruction and cost counts), `unlocated`. `instruction`: `owner`, `owner_symbol`, `cgu`, `ir`, nullable `cost` and `detail`, `locations` (list of `file`, nullable `line`/`column`, `frame`, nullable `symbol`). |
| `count`, `profile` | `count`: `cell` (architecture/compiler/operation/core/unit), `value`, `operations` (16). `profile`: `mode`, `unit`, `weight`, `total`, `samples`, `workload`, `sha256`. |
| `decision`, `proof mention`, `commit` | `row`; `match`; `sha`, `subject` respectively. Decision and proof hits are lexical (not verification evidence); blame shows the last committed owners of lines in the definition-to-last-attributed-line interval. |
| `suggestion`, `coverage` | `suggestion`: `name`, `selector`, nullable `asm_instructions` and `package`. `coverage` facts optionally give `status`, `reason`, `bodies`, `instructions`, `unknown_columns`, or `macro_locations`. |
| `view`, `layout`, `name`, `error` | No structured fields; use `text`. |

Historical function counts come from [`perf/baseline/costgate-functions.json`](../perf/baseline/costgate-functions.json),
not the operation totals in `costgate.csv`. They are exact **self** counts for
16 completed operations in that recorded build, not per-call counts or new
measurements. Add `--profile-capture DIR` (or its `profile.json`) to join a
prof-assert v1 capture by exact emitted name. It reports weighted self share
within the same privilege mode, including unattributed weight in the
denominator; loss or more than 5% unresolved samples/weight suppresses the
share. `ns` measures time; `cycles` is a cycle share, not time. No entry doesn't
mean zero; the capture digest identifies the sampled executable, not the
inspector's build. This is a diagnostic, not a calibrated profile assertion.

An MCP server would mainly wrap the existing versioned CLI response, adding
another process and configuration to keep in sync. An editor hover could make
source ranges more discoverable, but automatic builds on cursor movement would
be expensive and the editor lacks the workload target and capture context.
An explicit editor action or agent invocation can pass the range and reuse the
same paged result. Build neither integration until that workflow shows a gap.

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

## Five historical questions: raw tools versus one command

The bar for this local usability screen was the correct answer in one
invocation, with no timing-speedup target. Measure wall time until the
scripted evidence is available, commands issued, and stdout lines/bytes
including context. This measures extraction, **not** how long a person or an
agent reads the result. On one busy arm64 Mac with official stable 1.101.0,
LLVM 23.1.8, `cargo-show-asm` 0.2.65, and checkout based on `636db4be`,
alternate arms over three replays. Both arms used release debug info. Raw
artifact reads start from existing output; the command checks Cargo freshness
and also gathers the other facts, so the work is not equal. The table uses
three raw samples and two warm inspector samples (three for the ledger row).
The first inspector calls that rebuilt or waited on the build cache took
217.02 s, 84.24 s, 157.53 s, and 35.51 s respectively; they are not included
in the warm timings. No human reading time or second host was measured.

| Historical question and checked answer | Raw tools | Raw calls / lines / bytes / s | Inspector selector (default unless shown) | Inspector calls / lines / bytes / s |
| --- | --- | ---: | --- | ---: |
| Why is the moving-core process future **1,312 B**? `Suspend0` is child 288 B + awaitee 1,008 B at line 718, not the padded type size. | `rg` the `wait_with_output` namespace in LLVM, then grep environment, variant, member and await metadata; follow IDs and convert bits to bytes. | 2 / 4,393 / 487,493 / 0.154 | `-p ritsu-core-proto --test process ritsu-core-proto::process::Child::wait_with_output` | 1 / 14 / 1,465 / 3.566 |
| Where does `Signal::transition` increment its Arc? `executor.rs:219`. | `cargo +stable asm -p ritsu --lib --llvm --rust 'Signal>::transition'`; in raw LLVM locate `atomicrmw add`, follow `!dbg`/`inlinedAt` with `rg`, then read lines 210–225 of `executor.rs`. | 3 / 662 / 46,846 / 2.311 | `ritsu::executor::Signal::transition` | 1 / 14 / 1,394 / 2.299 |
| Why did `Parker::unpark` survive inside `Signal::wake_by_ref`? Cost 395 exceeded threshold 250. | `cargo +stable asm -p ritsu-core-proto --lib --llvm --rust -C remark=inline 'Signal as alloc::task::Wake>::wake_by_ref'`; grep the saved stderr for `runtime.rs:2138:.*Parker.*unpark`. | 2 / 14 / 1,254 / 1.332 | `ritsu-core-proto::runtime::Signal::wake_by_ref` | 1 / 7 / 784 / 2.424 |
| What changed in `Queue::enqueue` since `6986c5a2^`? A `MutexGuard` drop on the unwind path. | Extract its old/new LLVM bodies with `awk`, `diff -u` the `invoke` / `MutexGuard` lines (one shell command); read `git show 6986c5a2 -- crates/ritsu/src/executor.rs`. | 2 / 119 / 9,036 / 1.864 | `ritsu::executor::Queue::enqueue --against '6986c5a2^' --view ir` | 1 / 103 / 3,965 / 0.850 |
| What exact self work was recorded for `Signal::transition` on x86-64 spawn? 1,568 instructions per 16 operations. | `jq` select `/spawn/ritsu/` keys and `<ritsu::executor::Signal>::transition` in the ledger; grep the denominator in `zero-cost-checks.md`. | 2 / 6 / 396 / 0.120 | `ritsu::executor::Signal::transition` | 1 / 14 / 1,394 / 2.038 |

Raw LLVM in the future/atomic/revision rows was the cached compiler output
under `target/ir-debug`; the raw missed-inline row reused stderr from its cold
Cargo build. Byte counts exclude that saved file except the matching line.
`ir-debug` cut the number of commands on all five and the bytes on four. It
was not consistently faster: cached grep or a known ledger lookup is cheaper
than checking a build and joining evidence. The conclusion is less evidence
to sift through, not faster compilation or faster answers in every workflow.

## Body-only lint trial: not adopted

Before the trial, require all six judgments on at least eight of ten hot
functions, with every planted fault identified. Cut at a function's own
optimized LLVM body, including its inlined code; do not follow callees or
infer path frequencies. Try strict diagnostic limits: no named allocator,
lock or panic edge, no dyn call, no explicit copy over 64 B, and zero emitted
atomic sites. These are screen values, not proposed product budgets. A
register call does not identify a dyn target, aggregates/unknown copy lengths
need more evidence, and no standalone body is not a pass. A loop does not
invalidate a count of static sites; it does invalidate a per-execution bound.
This narrower trial is distinct from the [whole-artifact screen](static-cost-checks.md)
(and its path-sensitive follow-up on `exp/static-cost-checks-2`).

| Package / workload | Complete six-rule judgments | Inconclusive |
| --- | --- | --- |
| `ritsu --test executor` | `Signal::transition`, `Queue::enqueue`, `Signal::wake` | `LocalExecutor::tick` (indirect and aggregate copy); `Queue::wait` (indirect) |
| `ritsu-core-proto --test runtime` | `Signal::wake_by_ref`, `Parker::unpark` | `run_worker`, `run_limited`, `Locked::push_woken` (no standalone body under these selectors) |

Both workload builds and the library cross-check used stable 1.101.0 on
arm64 macOS. The temporary trial read the same `Function.sites` as the CLI;
it called a direct hit over, left inline asm, register calls and unrecovered
copy lengths inconclusive where relevant, and did not recurse. In the
fixture, the Box, mutex, conditional panic, 512 B copy and atomic increment
were visible. The planted `dyn FnMut` left an indirect edge, not proof of its
target type. Five of ten functions were fully decided, and the dyn control
was not definitive. Do not ship allow/warn/deny annotations or add a CI gate.
The site witnesses remain useful in the inspector.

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
independent IR/asm duplicates. The warm path uses Cargo freshness and a per-CGU symbol/offset index.
Symbol queries scan captured IR for direct edges; source selections also read
metadata for the candidate modules without redisassembling the executable.

This is an on-demand witness, not a new cost gate. It adds debug metadata to
the selected release recipe; it is not the measured linked binary or a
runtime count. Only emitted bodies/locations are visible; backend-lowered
copies or atomics, arbitrary indirect targets, and LTO/linker changes may
need linked disassembly. Source diffs compare net static sites, including explicit copies of any
known size; inspect IR for work that moves or has unchanged counts.
The normalized ASM diff keeps operands and ABI roles where possible, but
is not an equivalence checker. The cache is `target/ir-debug/`; cold workload
builds can take minutes. Comparing a revision builds its Cargo code: use
trusted revisions only.
