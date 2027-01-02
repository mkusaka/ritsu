# Contributing to Ritsu

Start with the [design](docs/design.md), [roadmap](docs/plan.md) and latest
[progress entry](docs/progress.md). Check [status](docs/status.md) for work
already in flight. See the [README](README.md#development-and-cloud-setup)
for setup and [AGENTS.md](AGENTS.md) for integration checks.
A change that makes a repository page wrong must correct or delete it in the same branch.

On macOS, run `rustup target add --toolchain stable x86_64-unknown-linux-gnu` once, then check Linux-only warnings with
`cargo +stable clippy --locked --target x86_64-unknown-linux-gnu -p ritsu-core-proto --all-targets -- -D warnings`.

## Security audits

Repeat the [runtime](docs/security-runtime.md) and [protocol](docs/security-protocols.md)
audits before replacing a core or protocol implementation and before each release.
When designing a feature that takes input from a peer, answer the audit questions
in the design before writing code.

## TLS compatibility at release time

Use `ritsu_tls::rustls` in consumer examples. Its types appear in public
signatures, so an incompatible rustls upgrade is a breaking change for
`ritsu-tls`, even if the signatures look unchanged.

## How we make design decisions

Use this process for architecture changes and performance work. For a small
fix, reproduce the problem, add a regression test, make the change and run
the relevant checks. Keep the evidence proportional to the decision.
A repaired defect or performance finding [names its guard](docs/finding-guards.md), or says why none fits.
Update the [performance guide](docs/performance-guide.md) with each performance trial result in the same commit as its decision row.

A commit that removes tests or assertions, weakens what one expects, or touches
a model shared with a fuzz target says why in a `Tests:` line of its message.
`scripts/test-cuts.py` asks for it in `check.sh affected`. It counts assertions,
so it does not see a weaker expected value.

1. **Define the goal.** Name the workload or user-visible problem, the
   current baseline and the guarantees that must survive the change.
2. **Identify the principle.** Explain why the problem might occur. Use the
   [performance guide](docs/performance-guide.md#order-of-work) to diagnose slow
   cells and [principles](docs/principles.md) for cases where a design idea fails.
3. **Study prior art.** Look at comparable runtimes and at other systems
   facing the same constraint, such as databases, browsers or operating
   systems. Cite the source and revision. Explain which assumptions carry over.
4. **Propose alternatives.** Keep the current implementation as a control.
   Predict what each alternative changes and what would refute the explanation.
5. **Set the criteria before measuring.** Choose workloads, references,
   thresholds, validity checks and reasons to call a result inconclusive.
   Write prediction limits separately from adoption limits. Missing a predicted
   saving rejects the prediction, not a smaller harmless improvement.
   Put the workload that could refute the design in the screen, not just
   favorable cells. If a replay's calibration error is as large as its
   predicted miss, leave the design open and improve the calibration.
   Use several hosts even for the first screen. Pair arms within each host
   before combining hosts: [one host misled us twice](docs/http2-cpu.md).
6. **Prototype and verify.** Compare like workloads on official stable Rust.
   Record revisions, hosts, samples and uncertainty. Evaluate correctness,
   complexity and proof obligations. Label results as modeled, observed on
   a replica or measured on the implementation being judged. Separate
   measured effects from inferred causes, tests from proofs, and verified
   code from trusted assumptions.
7. **Decide.** Ask another contributor to try to refute the design before
   adoption. Record what was adopted, rejected or left open in the
   [decision log](docs/decisions.md), including failed trials. Link the
   evidence and state what would change the decision.
8. **Return the lesson to the project.** Add reusable findings and their
   limits to [principles](docs/principles.md). Keep workload-specific
   results in the experiment report.

An investigation ends with its finding on the page that owns the topic, even
when no code or decision changes. Use the existing page where one fits, record
what the evidence rules out and what remains open, and link rather than repeat.

For a worked example, follow the [task core goals](docs/task-core.md) to the
[per-worker queue experiment](docs/task-core-shards.md). Keep next steps
in the roadmap, active questions in status and dated evidence in progress.
Link to the report from each place that needs it.
