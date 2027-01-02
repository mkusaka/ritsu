# Ritsu

A Rust async runtime built alongside machine-checked specifications. Experimental, unpublished, and not yet verified end to end. See [what remains for 1.0](docs/one-zero.md).

**Using Ritsu**

- [Coming from Tokio](docs/coming-from-tokio.md): migrate a service or keep libraries that need Tokio or hyper traits
- [Guide](docs/guide.md): tasks, blocking work, cancellation, channels, timeouts, files and current limits
- [Runtime](docs/runtime.md), [I/O](docs/io.md), [file system](docs/fs.md), [owned file operations](docs/files.md) and [io_uring](docs/uring.md). [Platform support](docs/platforms.md)
- [Signals, child processes and standard streams](docs/os.md)
- Companion crates: [HTTP/1.1](crates/ritsu-http), [TLS](crates/ritsu-tls), [WebSocket](crates/ritsu-ws) and [entry point attributes](crates/ritsu-macros)

**Changing Ritsu**

- [How we work](docs/way-of-working.md): from a question to main
- [Security policy](SECURITY.md): how to report a vulnerability in private
- [Status](docs/status.md), [design](docs/design.md), [roadmap](docs/plan.md), [decision log](docs/decisions.md) and [engineering log](docs/progress.md)
- [Synchronization primitives](docs/primitives.md) and [performance measurements](docs/performance.md)

**Checking the proofs**

- [Acceptance ledger](docs/p0.md) and [trusted boundaries](docs/tcb.md)
- [End-to-end witnesses](docs/e2e.md), [task rights and progress](docs/temporal.md) and [memory model experiments](docs/memory.md)

The [docs directory](docs) has notes on individual components.

Ritsu runs standard Rust futures on a local executor or a bounded worker pool. In the [core-switch rehearsal](docs/task-core-stage2.md), workers can resume Send tasks on another thread and share one event queue. Non-Send tasks stay on their local executor. The rehearsal is not a release or an adoption decision. A proof about an abstract transition system does not certify the executor or the Rust memory model.

## Try it

Ritsu supports [Rust 1.95 or newer](docs/rust-version.md). Use current stable
from rustup to run the examples. The first prints `42`.

```sh
cargo +stable run --locked -p ritsu --example hello
cargo +stable run --locked -p ritsu --example roundtrip
cargo +stable run --locked -p ritsu --example counter
cargo +stable bench --locked -p ritsu --bench spawn_join
```

Use `LocalExecutor::spawn_local` for a local future, including a non-Send future. Drive it with `run_until` or `tick`. Dropping an attached task requests cancellation. Call `detach` to let it continue while the executor runs. A blocking poll stalls the owner. Use `Runtime::new(workers, capacity_per_worker)` to submit Send futures across worker threads, with one limit of `workers × capacity_per_worker`. The roundtrip example combines a task group, a deadline and TCP over loopback. The counter example uses `Runtime::new(4, 32)` and a bounded queue to process 128 requests.

## Development and cloud setup

See [Contributing to Ritsu](CONTRIBUTING.md) for how we compare designs, test hypotheses and record decisions.

For a disposable x86_64 Linux environment with rustup, curl, unzip, tar and sha256sum on PATH, run the following from the checkout. Allow downloads during setup. The script updates stable, installs Rust 1.100.1 for Verus, replaces cargo-nextest in Cargo's bin directory and registers a development toolchain named ohm. Keep the checkout path stable for the toolchain link.

```sh
bash scripts/bootstrap.sh
bash scripts/bootstrap.sh --kani
bash scripts/check.sh fast
bash scripts/check.sh extended
```

On an arm64 Mac, `bash scripts/bootstrap.sh` provides only the pinned Verus release and Rust 1.100.1. Then run `bash scripts/check.sh proofs`. Most other mutation suites need GNU tools and Linux.

On x86-64 Linux or an arm64 Mac, `bash scripts/bootstrap.sh --kani` installs the pinned Kani bundle and compiler under `.tools/kani`, without changing the default toolchain. Run `bash scripts/check.sh kani` for the bounded checks and their defect controls. The default check includes them, and `bash scripts/check.sh affected` selects those whose inputs changed. Both stop if the bundle is missing.

Use [Ohm](https://github.com/astral-experiments/ohm-rust) for local iteration only. Set `WITH_OHM=0` to skip its installation and omit the fast command. The default check runs official stable formatting, Clippy, nextest, doctests, examples, standalone Verus and Kani checks. Use `stable`, `proofs`, or `kani` to run one suite. Use `affected` for the source checks and the proof cases whose inputs changed. The [defect source checks](docs/defect-lints.md) provision a checkout-local Python venv on first use. Override `VERUS` with an absolute executable path for a separate installation. Cargo alone does not run proofs.

The extended command adds the two standalone Loom suites, verus-tla, wake and slot and buffer mutation controls, comparison harness linting and allocation checks. It needs network access for uncached dependencies. To include the separate iRC11 experiment, set `IRC11_VERUS` as described in [memory experiments](docs/memory.md). [CI](docs/ci.md) runs the suites that a change can affect. The strict ring suite requires kernel support and runs with the optional feature enabled. The suite ohm uses a development compiler. It does not replace the stable checks.


## Linux file operations

Enable the `uring` Cargo feature and create `ritsu::uring::Driver::new(32)`.
The driver owns a dedicated ring thread. A request takes ownership of a file
and vector and returns a future. Cancellation is effective before dispatch.
After dispatch the driver drains the operation even when the caller leaves.
See the [example and limits](docs/uring.md). Run `bash scripts/check.sh uring`
to require native I/O on a compatible host.

### Additional acceptance checks

On Linux, run `bash scripts/dependencies.sh` for the four Cargo graphs.
Use `bash scripts/check.sh extended` for stable, executable proofs, Loom,
temporal checks, controls and comparison builds. Install nightly with Miri
before `bash scripts/check.sh miri`. A host permitting ring setup is
required for `bash scripts/check.sh uring`. The strict job forbids fallback.
See the ledger for the distinction between these tests and verification.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Unless you state otherwise, any
contribution you submit for inclusion is dual licensed as above, without
additional terms or conditions.
