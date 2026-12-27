# Assessment of the Verus layer

Measured on 2026-12-27, around commit 454c1f2, on a ten-core arm64 Mac with a
load average of about 350. Wall times there say little, so this page gives CPU
seconds. CI figures cover the last 150 completed runs of the Checks workflow.

## Verdict

The proofs are sound engineering with unusually few assumptions. The way they
attach to production code is the problem. Replace the shared macros with plain
functions that carry their contract as an attribute. A [pilot](#pilot) on the
one-shot slot kept the proofs and all controls, added no dependency, and
survived the harmless edits that broke the macro version. Migrate steps when
they are touched, starting with those that have one client.

Red CI had a simpler cause. Proofs were pushed without having been run. The
new [affected check](proof-guide.md#run-it) addresses that independently.

## What works

- No proof uses `assume`, `admit`, `external_body` or `assume_specification`.
  The one `external_type_specification` belonged to a deleted worker backend.
- 393 of 410 roots reach production source.
- Negative controls check the expected message, not only the exit code.
- Verification is cheap. Of 242 roots, 9 need more than ten CPU seconds.
- Little code is copied. Of 4,246 functions longer than about two lines, 12 are
  verbatim copies, 88 lines in total.

| Roots | Count | CPU sum | Median | Maximum |
| --- | ---: | ---: | ---: | ---: |
| `proofs` directories | 182 | 330 s | 1.2 s | 12 s |
| verus-async/temporal | 28 | 74 s | 1.8 s | 15 s |
| verus-memory/irc11, debug verifier | 32 | 356 s | 3.5 s | 112 s |

The reported 32 minute run used 259 CPU seconds for 187 roots. It waited for
a busy machine. The irc11 maximum is worker_visits, since deleted, which was stopped early.
In an earlier run it exceeded its resource limit on macOS. This work does not
change any of its inputs.

## What does not work

**Macros.** 85,000 lines of proof code contain 941 `include!`. Production has
193 and 350 `macro_rules!`. A body inside a macro is not formatted, has no
useful editor navigation, and cannot carry a doc comment. Each client matches
its exact tokens and restates its contract. Of 180 step macros with proof
clients, 132 have one such client and 48 have two to six. Including one file
by two routes makes the macro name ambiguous, which broke at least five jobs.

**Source checks.** 17 scripts with 5,700 lines compare or project production
text. They changed 156 times in two days. future-cuts.py changed 25 times, 21
of them together with production code. The premise that they cause most red
builds is not confirmed. They account for about 8 failed jobs.

**Red builds.** Failed jobs by cause, classified by error text in truncated
logs. A job can count under two causes.

| Cause | Failed jobs |
| --- | ---: |
| A proof does not verify | 48 |
| New or closed line in the coverage baseline | 22 |
| Client or test does not compile | 18 |
| Negative control | about 10 |
| Source check | 8 |
| Macro shape or ambiguous name | 6 |

Runtime proofs failed in 35 of 93 finished jobs and the coverage job in 22 of
116. In the slower suites newer pushes cancelled about a third of the jobs.

**Coverage.** 17 roots reach no production source. Nine share a model with a
connected root. Three are filled in by a script. That leaves five:
completion, recycler, temporal/fifo, temporal/vacancy and message_passing. The
last two are a rank lemma and a teaching example. Nothing tied the first
three to code. Since then temporal/fifo uses the queue functions of the local
executor. The models of [completion](completion.md) and
[recycler](recycler.md) were deleted, and their pages name the tests instead.

One call to a shared step clears a whole function from the direct list. About
60 functions are cleared that way and also change shared state themselves.
The report now lists them. The list includes false positives, such as a
function that only takes the lock for the step.

**Unused lemmas.** 157 of 2,501 proof and spec functions are never named
elsewhere. Most are final theorems, which nothing calls by design. A name
scan cannot tell a theorem from a leftover, so none were deleted. No proof
file is unreachable. The former macOS poll driver was compiled only for tests
and existed only for its proofs. It is deleted with them.

## Reuse by another project

Neither crate is published, and neither has an interface for proofs. A client
includes files by path, and 28 of 42 verus-async roots and 16 of 84
verus-memory roots include Ritsu source.

| Part | Reusable | Reason |
| --- | --- | --- |
| Data structures in verus-memory: Arena, slabs, BoxQueue, Strong, TimingWheel, oneshot | Yes, as ordinary Rust | Independent of Ritsu. The proof covers steps, not the public API |
| Slot transitions and budget | Yes, with contracts | Small, generic, no Ritsu types |
| temporal/service.rs, rank and handoff lemmas | Yes | Used by 16 files. Needs verus-tla |
| irc11 queue and retry lemmas | With effort | Used by 34 and 17 files, but needs a source build of Verus |
| Worker, fleet, admission and driver proofs | No | They describe Ritsu's scheduler |
| Source checks and coverage | No | They name Ritsu functions and paths |
| run-proofs.py | Yes | Only the lists at its top are specific |

Do not publish a proof library yet. Contracts on plain functions are the
precondition, because a contract inside a client cannot be imported.

## How other projects connect Verus to Rust

| Project | Connection | Lesson |
| --- | --- | --- |
| [Verus](https://github.com/verus-lang/verus) | `verus!` for new code. `#[verus_spec]` on ordinary functions for existing code | The guide recommends attributes for production code. Its default setup makes the crate depend on vstd and the macros |
| [vostd](https://github.com/asterinas/vostd) | A verified copy of Asterinas OSTD. 244 files use `verus!`, 109 use `verus_spec` | Asterinas itself contains no Verus. The copy tracks two different upstream versions, so a fork drifts |
| [VeriSMo](https://github.com/microsoft/verismo) | Written in Verus, with vstd pinned from crates.io | Works for a new code base that accepts the dependency |
| [verus-tla](https://github.com/anvil-verifier/verus-tla) | A proof library with an ordinary crate interface | The model for sharing lemmas |

`cfg_attr(verus_only, ..)` keeps the benefit of attributes without the
dependency. Verus sets that cfg itself. It warns that code under the cfg can
be unsound, so scripts/tcb.py accepts only contracts, imports and proof blocks.

## Pilot

The one-shot slot and the critical sections of the one-shot channel are now
plain functions in [transitions.rs](../crates/verus-memory/src/transitions.rs)
and [oneshot_steps.rs](../crates/ritsu/src/channel/oneshot_steps.rs). Eleven proof
roots and two Loom clients load them as modules.

| | Shared macro | Attribute |
| --- | --- | --- |
| Verified functions in publication.rs | 10 | 10 |
| CPU time of that root | 0.67 s | 0.65 s |
| Doc comment, `#[inline]`, reordering, trailing comma, extra function | Each breaks the proof | All verify |
| Renamed parameter | Verifies | Verifies |
| rustfmt | Skips the body | Formats it |
| Contract | In each client | Beside the code, once |
| New dependencies | | None |

The missing-restoration control still fails at the postcondition of take. A
new control breaks poll_once itself. Before, only the client was mutated.
Other builds drop the attributes before they are resolved.

Costs found. A path attribute inside an inline module resolves from a
directory named after it, so one client needed a three-line include file. A
loop invariant needs `proc_macro_hygiene` in the proof root. `mem::replace`
has no Verus specification, so bodies keep `mem::swap`. Contracts add lines
to production files, about 35 in this pilot for six functions.

## Recommendation

Migrate, but do not stop other work for it. Counts are from a text scan and
approximate.

1. Now: write every new step this way. Convert `budget`, `waiter` and `join`
   in verus-async. They are generic and have the most clients.
2. Then the plain steps, about 146 macros and 2,900 lines with 347 client
   files. Take one production file per commit, single-client macros first.
   Skip files that another branch is changing.
3. Then the 14 steps with loops.
4. Leave the 69 macros that take atomics or proof arguments. Rust, Loom and
   iRC11 need different calls there, and an attribute cannot express that.
   Revisit when Verus offers one atomic interface for them.
5. As decisions become plain functions, delete the matching source checks.
   Start with drive-proof, vacancy-proof and driver-token, which rewrite text
   before verifying it.

The pilot changed 16 files for two macros. Step 2 is therefore a few hundred
file edits, mechanical but with a review of each contract. Verification of a
typical commit is short: over the last 150 commits the median affected two of
259 checks and the largest 18.

Stop if a contract cannot be stated without production-only ghost state. That
step belongs in group 4.
