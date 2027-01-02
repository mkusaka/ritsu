# Writing a proof

One page for proof authors. [The assessment](verus-layer.md) explains why the
layer looks like this. [Trusted boundaries](tcb.md) lists what stays assumed.

## Before you start

Decide whether the claim can be proved with the current tools, and write the
decision down. For recovery during unwinding, kernel behavior and arbitrary
user callbacks, name the assumption and add a test. A proof that reaches no
production source has low priority.

`Pending` is not evidence of emptiness. A poll can yield for a budget,
interruption or another wait even with work available. Model the environment
as able to interrupt any number of times, including on consecutive attempts.
State any fairness or availability assumption needed for eventual progress.
Check both that each turn does bounded work and that useful work still gets
done under those assumptions: doing nothing satisfies the first, and retrying
forever inside one poll can satisfy a progress example without a bound.

## Using independent tools

**Adopted:** Use every usable proof tool that can check an obligation here,
even if a test or another verifier already covers it. Different assumptions
can expose each other's mistakes. Decline a tool only with evidence that it
does not run, is abandoned or cannot say anything about the code in question.
Overlap alone rules out none of them. [The checker page](checkers.md) lists
what Kani, GenMC, herd7, Creusot, Flux, Prusti and Aeneas check here, and
[Kani scheduling](ci.md#kani-scheduling) where bounded checks run.

**Porting policy adopted:** A tool that does not support our compiler may be
forked and ported. The first port is [GenMC on LLVM 23](checkers.md#genmc-on-stable-rust-ir),
which its release does not list. Keep a fork separate from Ritsu because
of its license, verify it on native compiler output, and offer the changes
upstream after the owner agrees. Do not count an unvalidated port as coverage.

**Adopted:** Add a project Verus library when a defect exposes a missing
property that can be reused. The [proof kit](proof-kit.md) is the first, not a requirement
to use a particular library. Pair a per-turn work bound with a useful-progress
property and keep their assumptions explicit.

**Adopted test priority:** Start with hostile peers and callbacks. Six of ten
recently reviewed defects needed them to expose the failure. Script the peer
or callback so the test exercises the actual wait, cancellation or delivery
cut. Then add small exhaustive or larger sampled schedules where those checks
can distinguish another wrong behavior. Keep independent memory checks even
if a particular set of failures did not need undefined behavior to occur.

## Choosing a feature for a production proof

| File I/O obligation | Production function | Before | If wrong |
| --- | --- | --- | --- |
| Block the inner poll on the owner or its live reaper | `self_wait` | Proved through a macro; the trace repeats the rule | A callback can deadlock shutdown |
| Publish once and detach exactly the old observers | `exit_signal` | Proved through a macro, tested with Loom | A second result can hide a failure or strand a listener |
| A recovery scan cannot wrap the count or forget queued backup work | `next_scan` | One step proved through a macro; saturation tested | Repeated failures can misreport the recovery history |

On [Verus 0.2026.12.27.fb52791](../scripts/bootstrap.sh):

- For a pure rule, put `verus_verify(dual_spec, open)` above `verus_spec`.
  [self_wait](../crates/ritsu/src/exit_steps.rs) uses `returns` to link the
  call to the generated spec. The [drain trace](../crates/ritsu/proofs/drain_poll.rs)
  uses the same name. Keep independent policy clauses: a wrong body changes
  its generated spec too. Use `old` and `final` instead for mutable arguments.
- Use `no_unwind` to rule out unwinding from a step. Use `opens_invariants none`
  to forbid opening invariants. Neither proves cleanup on panic.
- For a history, try vstd before writing recursive lemmas. [scan_history](../crates/ritsu/proofs/retirement_delivery.rs)
  uses `lemma_filter_len_push` and `lemma_seq_contains_after_push` to count
  scans up to saturation and remember any backup across status-only updates.
  It checks the production step, not the lock, kernel or callback delivery.

## Connect the proof to production code

Write the step as an ordinary function in its own file and attach the
contract. The [one-shot slot](../crates/verus-memory/src/transitions.rs) is
the example to copy.

```rust
#[cfg(verus_only)]
use vstd::prelude::*;

/// Close the slot and return its previous state.
#[cfg_attr(verus_only, verus_spec(out => ensures *final(slot) == Slot::<T>::Closed, out == *old(slot)))]
pub fn close<T>(slot: &mut Slot<T>) -> Slot<T> { /* plain Rust */ }
```

- Types need `#[cfg_attr(verus_only, verus_verify)]`. Loop invariants use
  `#[cfg_attr(verus_only, verus_spec(invariant ..))]` on the loop. Proof steps
  use `#[cfg(verus_only)] proof! { .. }`. See
  [drain_steps.rs](../crates/ritsu/src/drain_steps.rs).
- For loop invariants, every root needs `#![feature(proc_macro_hygiene)]` at its
  start. An included file cannot have that line. If other clients include the
  root, move its text to proofs/support, as
  [drain_batch.rs](../crates/ritsu/proofs/drain_batch.rs) does.
- Definitions that contracts share live in
  [proofs/specs](../crates/ritsu/proofs/specs). A step imports them with
  `#[cfg(verus_only)] use super::{..}`, and its clients include the file.
- The proof root loads the file with `#[path = "../src/transitions.rs"] mod
  transitions;` and imports from it. Loom clients do the same.
- A step that calls other shared steps imports them with `use super::{..}`.
  Production and the proof root both provide those names.
- Inside an inline `mod x { .. }`, a path attribute starts at a directory
  named x. Put the attribute in a small included file instead, as
  [oneshot_steps.rs](../crates/verus-async/temporal/oneshot_steps.rs) does.
- Use `verus_only` only for contracts, imports and proof blocks. On a statement
  Verus would check code that never runs, so `scripts/tcb.py` rejects it.
- A function without `verus_spec` is not verified, and Verus says nothing.
  `scripts/tcb.py` rejects one in a file that attaches contracts elsewhere.

Older steps are `macro_rules!` bodies shared through `include!`. Each client
matches their exact tokens and restates the contract. Do not add new ones.
Edit an existing one only together with every client that `git grep` finds.

Do not add another script that projects source text. The existing ones
compare production text with reviewed text because some calls have no Verus
model. Prefer to move the decision into a plain function.

## Run it

```sh
bash scripts/check.sh affected                # optional wide diagnostic
python3 scripts/run-proofs.py path/to/root.rs # one root
python3 scripts/run-proofs.py --all           # everything this machine can check
```

`affected` compares your commits and edits with the merge base of origin/main.
It runs each root and source check that reads a changed file, directly or
through includes. For a generated root, inputs include repository modules
read by Verus even if the Python script never opened them. A pass is reused
only while the inputs and the verifier are identical. Add `--list` to
run-proofs.py to see a selection, and `--fresh` to ignore stored passes.

Roots in verus-memory/irc11 need the weak-memory verifier. It is found under
`.tools/weak` of this checkout or of one around it, or name it in
`IRC11_VERUS`. See [memory](memory.md). Without it the last line of the output
names what was skipped.

The command also names the suites with negative controls that read a changed
file. `scripts/landing.py` can run local diagnostics, but [full Checks on CI](ci.md#before-pushing-and-landing)
is required for landing. Run the changed proof module before pushing a working
branch; the wider local `affected` check is optional.

When a source check fails, it prints the first difference and the production
lines that changed since it last passed. If code only moved, update the text
in the script. If an operation, its order, a lock scope or a memory ordering
changed, update the proof that the script feeds first.

If the coverage check reports a new gap, either connect the function or run
`python3 scripts/proof-coverage.py --update` and explain the gap in the commit.

## When the resource limit runs out

A clause that relates neighbours, such as `forall|k| step(q[k], q[k + 1])`, leads
the solver from each entry to the next one. The proof may still end quickly. A
negative control cannot, because it fails only after the whole search. So a
harmless edit elsewhere can turn an expected failure into an exceeded limit.

- Keep the chain opaque with `hide`, and take out one step with a small lemma.
  See `closing_step` in
  [the retired box queue proof](https://github.com/mkusaka/ritsu/blob/2aa0a1c3d025194f7e2f9ccd527755291a79257124ee01b158900e63e5d9df16/crates/verus-memory/irc11/box_progress.rs).
- Measure it. `--output-json --time-expanded` prints the use of every function.
  The default limit is 30 million. Stay well under half.
- Try other seeds with `--smt-option smt.random_seed=N`. A proof that fails with
  one of them will fail in CI some day.

## What counts as evidence

| Tool or evidence | What a pass says | What it does not say |
| --- | --- | --- |
| Verus: production contract | The verified body meets the contract for all inputs satisfying the named preconditions and assumptions | That callers meet them, that the contract is strong enough, or that unchecked code is correct |
| Verus: projection, standalone model or iRC11 client | The projected text, model or stated memory histories meet their specification | That the projection is faithful, the implementation refines the model or native atomics produce those histories |
| Kani | All inputs and paths represented in the harness satisfy its assertions within the checked bounds (check unwinding and reachability) | Anything about larger bounds or excluded inputs |
| Loom | All explored-by-model interleavings and memory behaviors within the named bounds satisfy the checks | All native Rust executions, unsupported behaviors or schedules cut off by the bounds |
| Shuttle | The sampled schedules met the assertions; save failing seeds for replay | Exhaustive scheduling or a weak-memory proof |
| Fuzzing and proptest | Sampled inputs met the oracle; keep minimized failures as regressions | Every possible input, peer or timing, or an oracle that catches every bug |
| Miri | No checked violation was observed in the executions run, under the chosen aliasing and interpreter model | All paths, all weak-memory orders, native kernel behavior, or a final Rust aliasing specification |

Use Verus for an invariant over arbitrary inputs, Kani for a bounded state or
arithmetic search, Loom for a small race, and Shuttle for larger schedule
searches. Use fuzzing for malformed input and stateful peers, proptest for
stated input properties, and Miri to check unsafe access, provenance and
aliasing on executed paths. Use native tests for OS behavior.

A claim is finished when a contract states it, production runs the verified
body, and a negative control breaks that body and is rejected with the
expected message. Use `scripts/mutate.py` to break the body. It leaves the
contract alone and fails if the text has moved. A control must check the
message, because a parse error also fails. Do not remove a regression or make
a fuzz peer less demanding to fit a smaller implementation. Preserve the
stimulus and oracle (including silence across repeated polls), or show that a
replacement exercises the same obligation.

Do not use `assume`, `admit` or `external_body` for production logic.
Check vstd and existing declarations before adding `assume_specification`:
it adds trust, not a proof of the external implementation. Record any new
boundary and its test in [tcb.md](tcb.md) in the same commit. Give each Verus
assumption an independent check with a second tool: for example Loom for an
ordering premise or a native test for a syscall premise. Record which part
that check covers and what remains trusted in the [assumption audit](proof-assumptions.md).
