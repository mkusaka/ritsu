# Ritsu

A Rust async runtime built alongside machine-checked specifications. Experimental, unpublished, and not yet verified end to end.

- [Architecture and verification boundaries](docs/design.md)
- [Implementation plan and parallel work packages](docs/plan.md)
- [Engineering log and evidence](docs/progress.md)

The first target is a local executor for standard Rust futures with cross-thread notification. The workspace separates executable scheduling policy from reusable proofs of task lifecycle and memory handoff. A proof about an abstract transition system does not certify the executor or the Rust memory model.
