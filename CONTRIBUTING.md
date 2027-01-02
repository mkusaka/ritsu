# Contributing to Ritsu

Start with the [design](docs/design.md), [roadmap](docs/plan.md) and latest
[progress entry](docs/progress.md). Check [status](docs/status.md) for work
already in flight. See the [README](README.md#development-and-cloud-setup)
for setup and [how we work](docs/way-of-working.md) for the path from an idea to main.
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

## What goes in a change

Use the [design and measurement process](docs/way-of-working.md#take-one-question-from-idea-to-main)
for architecture and performance work. Update the [performance guide](docs/performance-guide.md#keep-this-page-true)
in the same commit as the performance decision.

A commit that removes tests or assertions, weakens what one expects, or touches
a model shared with a fuzz target says why in a `Tests:` line of its message.
`scripts/test-cuts.py` asks for it in `check.sh affected`. It counts assertions,
so it does not see a weaker expected value.

An investigation ends with its finding on the page that owns the topic, even
when no code or decision changes. Use the existing page where one fits, record
what the evidence rules out and what remains open, and link rather than repeat.

For a worked example, follow the [task core goals](docs/task-core.md) to the
[per-worker queue experiment](docs/task-core-shards.md). Keep next steps
in the roadmap, active questions in status and dated evidence in progress.
Link to the report from each place that needs it.
