# 0052 Macros against contracts for Verus

**Question.** How do production code and proofs share the same source?

| Option | Result |
| --- | --- |
| `macro_rules!` bodies that both include | First form. Being replaced |
| Verus attributes on plain functions, removed in normal builds | In use for new code |
| A verified copy of the code | Not taken. A copy drifts, see [other projects](../verus-layer.md#how-other-projects-connect-verus-to-rust) |
| Scripts that project source text | Exists for calls without a Verus model. No new ones |

**What was tried.** A pilot on the one-shot slot, from
[the assessment](../verus-layer.md#pilot):

| | Macro | Attribute |
| --- | --- | --- |
| Verified functions | 10 | 10 |
| CPU time | 0.67 s | 0.65 s |
| Doc comment, new order or trailing comma | Breaks the proof | Verifies |
| Contract | Repeated in each client | Once, beside the code |

**Decision.** New steps are plain functions with contracts. Old ones move when they are
touched. The [guide](../proof-guide.md#connect-the-proof-to-production-code) shows how.

**Why.** A macro body is not formatted, is hard to navigate and breaks on harmless
edits. The attribute adds no dependency.

**What stays.** 69 macros take atomics or proof arguments. Rust, Loom and iRC11 need
different calls there. Macros and source checks caused only a few of the red builds. Most
came from proofs that nobody had run.

**What would change it.** One atomic interface in Verus for all three, or a contract
that needs ghost state in production code.
