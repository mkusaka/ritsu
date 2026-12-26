# Ritsu

A Rust async runtime built alongside machine-checked specifications. Experimental, unpublished, and not yet verified end to end.

- [Architecture and verification boundaries](docs/design.md)
- [Implementation plan and parallel work packages](docs/plan.md)
- [Engineering log and evidence](docs/progress.md)

The first target is a local executor for standard Rust futures with cross-thread notification. The workspace separates executable scheduling policy from reusable proofs of task lifecycle and memory handoff. A proof about an abstract transition system does not certify the executor or the Rust memory model.

## Try it

With stable Rust from rustup, run the local task and remote sender example. It prints `42`.

```sh
cargo +stable run --locked -p ritsu --example hello
cargo +stable bench --locked -p ritsu --bench spawn_join
```

Use `LocalExecutor::spawn_local` for a local future, including a non-Send future. Drive it with `run_until` or `tick`. Dropping an attached task requests cancellation. Call `detach` to let it continue while the executor runs. A blocking poll stalls the owner. There is no I/O driver or thread pool yet.

## Development and cloud setup

For a disposable x86_64 Linux environment with rustup, curl, unzip, tar and sha256sum on PATH, run the following from the checkout. Allow downloads during setup. The script updates stable, installs Rust 1.100.1 for Verus, replaces cargo-nextest in Cargo's bin directory and registers a development toolchain named ohm. Keep the checkout path stable for the toolchain link.

```sh
bash scripts/bootstrap.sh
bash scripts/check.sh fast
bash scripts/check.sh
```

Use [Ohm](https://github.com/astral-experiments/ohm-rust) for local iteration only. Set `WITH_OHM=0` to skip its installation and omit the fast command. The default check runs official stable formatting, Clippy, nextest, doctests, the example and standalone Verus checks. Use `stable` or `proofs` to run one suite. Override `VERUS` with an absolute executable path for a separate installation. Cargo alone does not run proofs.
