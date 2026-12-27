#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $(uname -sm) == 'Darwin arm64' ]]; then
  export VERUS="${VERUS:-$PWD/.tools/verus-arm64-macos/verus}"
fi
case "${1:-all}" in
  fast)
    cargo +ohm check --workspace --all-targets --locked
    cargo +ohm nextest run --workspace --locked
    ;;
  stable)
    python3 scripts/test-run-proofs.py
    python3 scripts/test-mutate.py
    python3 scripts/tcb.py
    # The runner names the production lines that changed when one fails.
    python3 scripts/run-proofs.py scripts/{future-cuts,ordered-set,shared-driver,observer-cuts,fair-queue}.py
    cargo +stable fmt --all -- --check
    cargo +stable clippy --workspace --all-targets --locked -- -D warnings
    cargo +stable nextest run --workspace --locked
    cargo +stable nextest run --locked -p ritsu --features diagnostics --test diagnostics --test diagnostics_hooks
    cargo +stable nextest run --locked -p ritsu-compat --all-features
    cargo +stable test --workspace --doc --locked
    cargo +stable run --locked --example hello -p ritsu
    cargo +stable run --locked --example roundtrip -p ritsu
    cargo +stable run --locked --example counter -p ritsu
    ;;
  miri)
    for suite in miri-memory miri-tasks miri-sync miri-io; do bash "$0" "$suite"; done
    ;;
  miri-memory)
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p verus-memory --lib --test box_queue --test inline_queue --test storage --test weak --test atomic_slot
    ;;
  miri-tasks)
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --test spawn -- \
        withdrawal_during_transfer busy_abort_and_stale_wakes pinned_reentry_can_cancel \
        stale_wakes_and_abort_handles shutdown_retires_sparse graceful_close_attempts \
        failed_release_observes
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --test ticket_executor delayed_result_callbacks
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --test inline --test atomic_pool --test ticket_pool --test cancellation --test reset --test drain --test future --test join_set --test alignment --test groups --test initialization --test worker_cleanup --test join --test poll_cleanup --test teardown
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib close_between_steal_and_install
    ;;
  miri-sync)
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --test blocking --test fanout --test rendezvous --test pipe --test phaser --test priority --test actor --test committed --test mailbox --test future_set --test stream --test task_local --test supervisor --test time
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib blocking::drain_tests
    ;;
  miri-io)
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib --features inline-readiness edge::tests
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib committed_poll_survives_panicking_observer_retirement
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib deferred_observer_
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib --features inline-readiness deferred_observer_
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib --features inline-readiness attempt_tests
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib files::tests
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib repeated_immediate_edges
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --test readiness expiration_drops_pending_once
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --test transfer --test clock_shutdown
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib --features uring monitor_tests
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib --features uring uring::budget
    # Only the synthetic descriptor fixture needs access to /dev/null.
    MIRIFLAGS="-Zmiri-disable-isolation -Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib --features uring uring::owner
    MIRIFLAGS="-Zmiri-disable-isolation -Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --test fs independent_loans
    ;;
  compact)
    bash scripts/dependencies.sh
    cargo +stable clippy --locked --workspace --all-features --all-targets -- -D warnings
    cargo +stable nextest run --locked -p ritsu --features compact --test compact
    cargo +stable nextest run --locked -p ritsu --features process --test signal --test process
    cargo +stable nextest run --locked -p ritsu --features process --lib process::
    cargo +stable nextest run --locked -p ritsu --features test-clock --test test_clock --test timer_properties
    cargo +stable test --locked -p ritsu --features test-clock --doc test_clock
    cargo +stable run --release --manifest-path perf/Cargo.toml --locked --bin cold
    cargo +stable run --release --manifest-path perf/Cargo.toml --locked --bin publication
    cargo +stable run --release --manifest-path perf/Cargo.toml --locked --bin remote
    cargo +stable run --release --manifest-path perf/Cargo.toml --locked --bin ticket_reuse
    cargo +stable run --release --manifest-path perf/Cargo.toml --locked --bin retirement
    cargo +stable run --release --manifest-path perf/Cargo.toml --locked --bin burst
    cargo +stable run --release --manifest-path perf/Cargo.toml --locked --bin compact_signals
    ;;
  uring)
    python3 scripts/test-soak-report.py
    cargo +stable clippy --locked -p ritsu --features uring --all-targets -- -D warnings
    RITSU_REQUIRE_DIRECT=1 RITSU_REQUIRE_URING=1 cargo +stable nextest run --success-output immediate --locked -p ritsu --features uring --lib --test uring --test files --test byte_stream
    cargo +stable test --locked -p ritsu --example soak
    cargo +stable build --locked -p ritsu --features uring --example soak
    RITSU_TICKET_STEALING=1 RITSU_SOAK_SECONDS=160 RITSU_REQUIRE_URING=1 timeout 250s target/debug/examples/soak
    RITSU_STALL_MS=3000 RITSU_ATOMIC_STEALING=1 RITSU_SOAK_SECONDS=30 RITSU_REQUIRE_URING=1 timeout 70s target/debug/examples/soak
    ;;
  models)
    bash scripts/memory.sh
    manifest=crates/ritsu/loom/Cargo.toml
    export CARGO_TARGET_DIR="$PWD/.tools/memory-target"
    cargo +stable fmt --manifest-path "$manifest" -- --check
    cargo +stable clippy --manifest-path "$manifest" --locked --all-targets -- -D warnings
    cargo +stable nextest run --manifest-path "$manifest" --locked
    ;;
  comparison)
    cargo +stable fmt --manifest-path perf/Cargo.toml -- --check
    cargo +stable clippy --manifest-path perf/Cargo.toml --release --locked -- -D warnings
    if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
      echo 'Timer storage: 60 seconds'
      timeout 120 cargo +stable run --manifest-path perf/Cargo.toml --release --locked --bin timer_storage
      echo 'Timer storage: 960 seconds'
      RITSU_TIMER_LONG=1 timeout 120 cargo +stable run --manifest-path perf/Cargo.toml --release --locked --bin timer_storage
      cargo +stable run --manifest-path perf/Cargo.toml --release --locked --bin socket_registration
      timeout 120 cargo +stable run --manifest-path perf/Cargo.toml --release --locked --bin worker_tcp
      timeout 120 cargo +stable run --manifest-path perf/Cargo.toml --release --locked --bin shutdown
      cargo +stable run --manifest-path perf/Cargo.toml --release --locked --bin network
      cargo +stable run --manifest-path perf/Cargo.toml --release --locked --features inline-readiness --bin network
      RITSU_REQUIRE_URING=1 cargo +stable run --manifest-path perf/Cargo.toml --release --locked --features native-files --bin files
      RITSU_REQUIRE_URING=1 cargo +stable run --manifest-path perf/Cargo.toml --release --locked --features native-files --bin depth
      RITSU_REQUIRE_URING=1 cargo +stable run --manifest-path perf/Cargo.toml --release --locked --features native-files --bin depth_loans
      bash scripts/ring-start.sh
    fi
    ;;
  affected)
    # Run this before each push. It takes seconds unless proofs changed.
    cargo +stable fmt --all -- --check
    python3 scripts/tcb.py
    python3 scripts/proof-coverage.py --check
    python3 scripts/run-proofs.py --changed "${@:2}"
    ;;
  temporal)
    for suite in liveness runtime-controls io-controls storage-controls; do bash "$0" "$suite"; done
    ;;
  liveness)
    bash scripts/temporal.sh
    ;;
  runtime-controls)
    bash scripts/slot-control.sh
    bash scripts/e2e.sh
    ;;
  io-controls)
    bash scripts/buffer-control.sh
    bash scripts/ring-control.sh
    bash scripts/sync-control.sh
    ;;
  storage-controls)
    bash crates/verus-memory/check-controls.sh
    ;;
  proofs|runtime-proofs|library-proofs)
    roots=()
    for model in crates/*/proofs/*.rs; do
      case "$1:$model" in
        library-proofs:crates/ritsu/proofs/*) continue ;;
        runtime-proofs:crates/ritsu/proofs/*) ;;
        runtime-proofs:*) continue ;;
      esac
      roots+=("$model")
    done
    python3 scripts/run-proofs.py "${roots[@]}"
    ;;
  all)
    bash "$0" stable
    bash "$0" proofs
    ;;
  extended)
    for suite in all models temporal comparison compact; do bash scripts/check.sh "$suite"; done
    ;;
  *) echo "Usage: bash scripts/check.sh [miri|miri-memory|miri-tasks|miri-sync|miri-io|fast|stable|compact|uring|affected|proofs|runtime-proofs|library-proofs|models|temporal|liveness|runtime-controls|io-controls|storage-controls|comparison|all|extended]" >&2; exit 2 ;;
esac
