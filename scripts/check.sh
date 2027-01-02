#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $(uname -sm) == 'Darwin arm64' ]]; then
  export VERUS="${VERUS:-$PWD/.tools/verus-arm64-macos/verus}"
fi
# Repeat stored answers of the verifier for the same input. See docs/ci.md.
if [[ -f "${VERUS:-.tools/verus-x86-linux/verus}" ]]; then
  VERUS=$(python3 scripts/cached-verus.py --install "${VERUS:-.tools/verus-x86-linux/verus}")
  export VERUS
fi
if [[ -n "${IRC11_VERUS:-}" ]]; then
  IRC11_VERUS=$(python3 scripts/cached-verus.py --install "$IRC11_VERUS")
  export IRC11_VERUS
fi
run_fixed() (
  local fixed=e27fb6f3377a6346feaf0610bd09aa40412f1e5489afe4c161b852f7e4203922
  local work
  git cat-file -e "$fixed^{commit}" 2>/dev/null || git fetch --no-tags origin "$fixed"
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT
  git archive "$fixed" | tar -xf - -C "$work"
  cd "$work"
  "$@"
)
case "${1:-all}" in
  fast)
    cargo +ohm check --workspace --all-targets --locked
    cargo +ohm nextest run --workspace --locked
    ;;
  # These take seconds and need no build. CI runs them for every push in its first job.
  selection)
    python3 scripts/test-ci-select.py
    python3 scripts/test-nightly-seeds.py
    python3 scripts/test-ci-run.py
    python3 scripts/test-landing.py
    ;;
  coverage)
    python3 scripts/test-proof-coverage.py
    python3 scripts/test-cached-verus.py
    result=0
    python3 scripts/proof-coverage.py --check || result=$?
    python3 scripts/proof-coverage.py >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
    exit "$result"
    ;;
  decisions)
    # Reads links in every page
    python3 scripts/test-audit-tests.py
    python3 scripts/audit-tests.py
    python3 scripts/test-decisions.py
    python3 scripts/test-package-links.py
    python3 scripts/decisions.py
    python3 scripts/checkers/modules.py
    bash "$0" defect-lints
    ;;
  defect-lints)
    python=.tools/source-lints/bin/python
    [[ -x $python ]] || bash scripts/bootstrap.sh --source-lints
    "$python" scripts/test-defect-lints.py
    time -p "$python" scripts/defect-lints.py
    ;;
  shear)
    bash scripts/shear.sh
    ;;
  similar)
    python3 scripts/test-similar.py
    python3 scripts/similar.py
    ;;
  deny)
    bash scripts/deny.sh
    ;;
  stable)
    python3 scripts/test-run-proofs.py
    python3 scripts/test-mutate.py
    python3 scripts/concurrent-types.py
    python3 scripts/test-mutation-gaps.py
    python3 scripts/test-swap-calls.py
    python3 scripts/mutation-gaps.py
    python3 scripts/tcb.py
    python3 scripts/models/help_bound.py
    cargo +stable fmt --all -- --check
    cargo +stable clippy --workspace --all-targets --locked -- -D warnings
    bash scripts/packages.sh
    cargo +stable nextest run --workspace --locked
    cargo +stable nextest run --locked -p ritsu --features diagnostics --test diagnostics --test diagnostics_hooks
    cargo +stable nextest run --locked -p ritsu-core-proto --features counters,diagnostics,test-clock --test counters --test diagnostics --test test_clock
    cargo +stable nextest run --locked -p ritsu-compat --all-features
    python3 scripts/h2spec.py
    # Mixed load on the new core. It ends itself if something hangs. See docs/core-soak.md.
    for spread in shortest home; do
      cargo +stable run --locked -p ritsu-compat --all-features --features ritsu-core-proto/diagnostics --example core_soak -- "spread=$spread" seconds=20
    done
    # --doc overrides doctest = false. The examples of these sources run in ritsu.
    cargo +stable test --workspace --exclude ritsu-loom --exclude ritsu-shuttle --exclude ritsu-core-proto --exclude ritsu-core-loom --exclude ritsu-core-shuttle --features ritsu/process,ritsu/diagnostics,ritsu/test-clock,ritsu-compat/tokio-io,ritsu-tls/http --doc --locked
    # The same sources under the name of the replay package, which --workspace leaves out.
    cargo +stable test --locked -p ritsu-http-replay --doc
    cargo +stable run --locked --example hello -p ritsu
    cargo +stable run --locked --example roundtrip -p ritsu
    cargo +stable run --locked --example counter -p ritsu
    ;;
  miri)
    for suite in miri-memory miri-tasks miri-sync miri-io miri-proto; do bash "$0" "$suite"; done
    ;;
  miri-proto)
    # Give each part its own Cargo lock. Split the longer history and shutdown tests. Two parts
    # of each model run at a time. docs/security-runtime.md lists what is left out and why.
    result=0
    for wave in 'room rest' 'unit more'; do
      pids=()
      for model in '' -Zmiri-tree-borrows; do
        for part in $wave; do
          flags="$model -Zmiri-strict-provenance"
          filter=()
          case $part in
            room) tests=(--test room_check --test blocking_wakers --test shutdown --test shutdown_compat --test threads) ;;
            rest) tests=(--test task_history --test runtime --test groups --test group_check --test scopes --test term_check --test closing_check --test closing_links) ;;
            unit)
              # Miri lacks calls that these need.
              tests=(--lib)
              filter=(--skip process::tests --skip source::polling::attempt_tests --skip unix::receiver_pressure --skip io::socket_builder)
              ;;
            more) tests=(--test limit --test readiness --test readiness_check) ;;
          esac
          (
            export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}/${model:-stacked}-$part" MIRIFLAGS="$flags"
            run=(timeout 900 cargo +nightly miri test --locked -p ritsu-core-proto)
            "${run[@]}" "${tests[@]}" -- ${filter[@]+"${filter[@]}"}
            [[ $part == more ]] || exit 0
            # Of the files with sockets, these open none.
            "${run[@]}" --test net --test ritsu_sockets --test hostile_wakers --test inspect -- --exact many_timers_fire_in_time timers_never_fire_early_and_none_is_forgotten \
              a_timer_waker_that_panics_does_not_stop_the_runtime a_report_names_the_stuck_worker_and_what_waits
            # This test forgets two futures on purpose.
            MIRIFLAGS="$flags -Zmiri-ignore-leaks" "${run[@]}" --test sockets -- --exact \
              a_waker_that_panics_at_a_refused_source_harms_nobody_else
            # The only tests that open a socket and that Miri can run. It needs the real system.
            MIRIFLAGS="$flags -Zmiri-disable-isolation" "${run[@]}" --test sockets -- --exact \
              a_source_that_cannot_be_watched_is_an_error an_unreachable_peer_is_an_error_and_the_socket_goes_on
          ) &
          pids+=("$!")
        done
      done
      for pid in "${pids[@]}"; do wait "$pid" || result=$?; done
    done
    exit "$result"
    ;;
  miri-memory)
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p verus-memory --lib --test storage --test tickets
    ;;
  miri-tasks)
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --test spawn -- \
        an_immediate_spawn_cannot_take_a_reserved_seat busy_abort_and_stale_wakes pinned_reentry_can_cancel \
        stale_wakes_and_abort_handles shutdown_retires_sparse graceful_close_attempts \
        failed_release_observes
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --test remote_task --test stealing --test cancellation --test reset --test drain --test future --test join_set --test alignment --test groups --test initialization --test worker_cleanup --test join --test poll_cleanup --test teardown
    ;;
  miri-sync)
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --test blocking --test fanout --test rendezvous --test pipe --test phaser --test priority --test actor --test committed --test mailbox --test future_set --test stream --test task_local --test supervisor --test time
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib blocking::drain_tests
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --features runtime-debug --test native_sync guard_restores_mutations_before_failed_notification_and_cancellation
    ;;
  miri-io)
    # In-memory HTTP/2 transport; the response Date field needs the wall clock.
    MIRIFLAGS="-Zmiri-disable-isolation -Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu-http --lib -- --exact h2::tests::acceptance::pipeline::miri_driver
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib --features inline-readiness edge::tests
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib committed_poll_survives_panicking_observer_retirement
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib deferred_observer_
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib --features inline-readiness deferred_observer_
    MIRIFLAGS="-Zmiri-tree-borrows -Zmiri-strict-provenance" cargo +nightly miri test --locked -p ritsu --lib moving_core::source::polling::attempt_tests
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
  features)
    bash scripts/dependencies.sh
    # Dev dependencies enable internals, hiding unused test-clock accessors.
    cargo +stable clippy --locked -p ritsu --lib --features test-clock,signal -- -D warnings
    cargo +stable clippy --locked --workspace --all-features --all-targets -- -D warnings
    # Links in the documentation of the crates for users
    RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo +stable doc --locked --no-deps --all-features \
        -p ritsu -p ritsu-macros -p ritsu-http-proto -p ritsu-http -p ritsu-ws -p ritsu-tls -p ritsu-compat
    cargo +stable nextest run --locked -p ritsu-http-proto --lib --features unstable-h3 h3::qpack
    cargo +stable nextest run --locked -p ritsu --features process --test signal --test process
    cargo +stable nextest run --locked -p ritsu --features process --lib process::
    cargo +stable nextest run --locked -p ritsu --features test-clock --test test_clock --test timer_properties
    cargo +stable nextest run --locked -p ritsu --features test-clock --lib io::connect
    cargo +stable test --locked -p ritsu --features test-clock --doc test_clock
    cargo +stable nextest run --locked -p ritsu-http --features test-clock --test age --test recovery
    cargo +stable nextest run --locked -p ritsu-tls --features http --test https -E 'test(=a_silent_client_loses_its_connection_after_the_handshake_timeout)'
    cargo +stable test --locked -p ritsu-core-proto --features runtime-debug --test debug_locks --test runtime_debug
    cargo +stable test --locked -p ritsu-core-proto --features adaptive-lookout --test lookout -- a_lookout_that_blocks_second_hands_off_the_timer --exact
    cargo +stable run --release --manifest-path perf/Cargo.toml --locked --bin publication
    cargo +stable run --release --manifest-path perf/Cargo.toml --locked --features remote-memory --bin remote
    cargo +stable run --release --manifest-path perf/Cargo.toml --locked --bin retirement
    ;;
  uring)
    python3 scripts/test-soak-report.py
    cargo +stable clippy --locked -p ritsu --features uring --all-targets -- -D warnings
    RITSU_REQUIRE_DIRECT=1 RITSU_REQUIRE_URING=1 cargo +stable nextest run --success-output immediate --locked -p ritsu --features uring --lib --test uring --test files --test byte_stream
    cargo +stable test --locked -p ritsu --example soak
    cargo +stable build --locked -p ritsu --features uring --example soak
    RITSU_SOAK_SECONDS=160 RITSU_REQUIRE_URING=1 timeout 250s target/debug/examples/soak
    RITSU_STALL_MS=3000 RITSU_SOAK_SECONDS=30 RITSU_REQUIRE_URING=1 timeout 70s target/debug/examples/soak
    ;;
  models)
    bash scripts/memory.sh
    manifest=crates/ritsu/loom/Cargo.toml
    export CARGO_TARGET_DIR="${RITSU_MEMORY_TARGET_DIR:-$PWD/.tools/memory-target}"
    cargo +stable fmt --manifest-path "$manifest" -- --check
    cargo +stable clippy --manifest-path "$manifest" --locked --all-targets -- -D warnings
    cargo +stable nextest run --manifest-path "$manifest" --locked
    ;;
  atomic-cuts)
    python3 scripts/test-atomics.py
    time -p python3 scripts/checkers/atomics.py
    time -p python3 scripts/checkers/herd.py
    ;;
  genmc)
    export GENMC="${GENMC:-$PWD/.tools/genmc/RelWithDebInfo/bin/genmc}"
    rustfmt +stable --edition 2021 --config skip_children=true --check scripts/checkers/genmc.rs
    "$GENMC" --version
    rustc +stable -vV
    if (( $# == 1 )); then set -- genmc park seat oneshot task_join sites; fi
    for model in "${@:2}"; do
      time -p python3 scripts/checkers/genmc.py "$model"
    done
    ;;
  weak-loom)
    time -p cargo +stable test --locked --manifest-path crates/ritsu/loom/Cargo.toml --test native_sync
    time -p cargo +stable test --locked -p ritsu-core-proto --test publication_loom
    ;;
  comparison)
    cargo +stable fmt --manifest-path perf/Cargo.toml -- --check
    cargo +stable clippy --manifest-path perf/Cargo.toml --release --locked -- -D warnings
    if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
      cargo +stable run --manifest-path perf/Cargo.toml --release --locked --bin socket_registration
      run_fixed timeout 120 cargo +stable run --manifest-path perf/Cargo.toml --release --locked --bin worker_tcp
      timeout 120 cargo +stable run --manifest-path perf/Cargo.toml --release --locked --bin shutdown
      cargo +stable run --manifest-path perf/Cargo.toml --release --locked --bin network
      cargo +stable run --manifest-path perf/Cargo.toml --release --locked --features inline-readiness --bin network
      RITSU_REQUIRE_URING=1 cargo +stable run --manifest-path perf/Cargo.toml --release --locked --features native-files --bin files
      RITSU_REQUIRE_URING=1 cargo +stable run --manifest-path perf/Cargo.toml --release --locked --features native-files --bin depth
      RITSU_REQUIRE_URING=1 cargo +stable run --manifest-path perf/Cargo.toml --release --locked --features native-files --bin depth_loans
      bash scripts/ring-start.sh
    fi
    ;;
  kani)
    python3 scripts/kani_checks.py "${@:2}"
    ;;
  affected)
    # Optional local diagnosis. Check selection when a workflow or macOS trigger may change.
    python3 scripts/test-ci-select.py --changed "${2:-}"
    cargo +stable fmt --all -- --check
    python3 scripts/tcb.py
    python3 scripts/concurrent-types.py
    python3 scripts/proof-coverage.py --check
    python3 scripts/test-test-cuts.py
    python3 scripts/test-cuts.py "${2:-}"
    python3 scripts/checkers/modules.py
    python3 scripts/test-atomics.py
    python3 scripts/checkers/atomics.py
    python3 scripts/models/help_bound.py
    python3 scripts/test-audit-tests.py
    python3 scripts/audit-tests.py
    python3 scripts/decisions.py
    bash "$0" defect-lints
    bash scripts/packages.sh
    echo 'Not run here, only in CI: herd7, genmc, weak-loom, Flux, Prusti, Aeneas and Creusot. See docs/checkers.md'
    python3 scripts/run-proofs.py --changed "${@:2}"
    ;;
  stress-thread|stress-worker)
    # Every suite with fresh seeds. A failure prints its seed.
    export RITSU_STRESS_IO=${1#stress-} RITSU_STRESS_SECS=5 RITSU_STRESS_BASE="${GITHUB_RUN_ID:-$RANDOM}" RITSU_STRESS_TCP=0
    cargo +stable test --locked -p ritsu-stress --features test-clock --no-fail-fast
    ;;
  worker-stress)
    export RITSU_STRESS_IO=worker RITSU_STRESS_SECS=3 RITSU_STRESS_BASE="${GITHUB_RUN_ID:-$RANDOM}"
    cargo +stable nextest run --locked --release -p ritsu-stress --test-threads 2
    cargo +stable nextest run --locked --release -p ritsu --test io_driver --test io_driver_shutdown
    ;;
  demo-2|demo-4)
    bash scripts/demo.sh "${1#demo-}"
    ;;
  weak-even|weak-odd)
    # storage-controls runs the checks that need no weak memory.
    RITSU_WEAK_SHARD=${1#weak-} bash scripts/weak-parallel.sh
    ;;
  counts)
    # Allocations, sizes and system calls. They do not depend on the load of the host, so a number
    # that grew is a change of the code. See docs/baseline.md.
    (
      cd perf/baseline
      cargo +1.101.0 fmt --all -- --check
      cargo +1.101.0 clippy --locked --release --workspace --all-targets -- -D warnings
      cd go
      unformatted=$(gofmt -l .)
      test -z "$unformatted"
      go vet ./...
    )
    python3 perf/multicore/test_measure.py
    python3 perf/baseline.py counts --out "${RITSU_CI_OUT:-.tools/ci-out}/counts" | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
    ;;
  fuzz)
    # A minute for each target. The daily run takes twenty.
    RITSU_FUZZ_JOBS=${RITSU_FUZZ_JOBS:-$(nproc)} bash scripts/fuzz.sh "${RITSU_FUZZ_SECONDS:-60}"
    ;;
  autobahn)
    bash scripts/autobahn.sh
    ;;
  duplex)
    # A minute for each case. The daily run takes six.
    bash scripts/duplex.sh "${RITSU_DUPLEX_SECONDS:-60}"
    ;;
  worker-tcp)
    # This control requires the real fixed/stealing and reactor/worker topologies.
    run_fixed bash scripts/check.sh worker-tcp
    ;;
  ohm)
    cargo +ohm --version
    bash "$0" fast
    ;;
  windows)
    cargo +stable check --locked -p ritsu-compat --all-features
    cargo +stable clippy --locked -p ritsu --all-targets -- -D warnings
    cargo +stable test --locked -p ritsu -p verus-async -p verus-memory
    # The tests of the new core without sockets of its own. The models of Loom and Shuttle run elsewhere.
    core=(-p ritsu-core-proto --features diagnostics,test-clock --lib)
    for test in budget diagnostics groups inspect limit readiness ritsu_sockets runtime scopes shutdown supervise task_cost task_history test_clock threads; do
      core+=(--test "$test")
    done
    cargo +stable clippy --locked "${core[@]}" -- -D warnings
    cargo +stable test --locked "${core[@]}"
    ;;
  macos)
    cargo +stable tree --locked -p ritsu --edges normal --prefix none > "${TMPDIR:-/tmp}/graph"
    if grep -E '^(async-io|tokio|smol) ' "${TMPDIR:-/tmp}/graph"; then exit 1; fi
    cargo +stable clippy --locked -p ritsu --lib -- -D warnings
    cargo +stable test --locked -p ritsu --lib io::
    cargo +stable test --locked -p ritsu --lib --features inline-readiness io::
    cargo +stable test --locked --workspace --all-features --exclude ritsu-core-proto
    # Exact counter assertions need a fresh process for each test.
    cargo +stable nextest run --locked -p ritsu-core-proto --all-features
    cargo +stable run --manifest-path perf/Cargo.toml --release --locked --bin network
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
    python3 scripts/run-proofs.py \
      scripts/ring-control.sh scripts/http1-control.sh scripts/websocket-control.sh \
      scripts/buffer-control.sh scripts/sync-control.sh scripts/http2-control.sh \
      scripts/streams-control.sh scripts/channel-control.sh scripts/hpack-control.sh scripts/proof-kit-control.sh \
      scripts/h3-control.sh scripts/qpack-control.sh scripts/h3-fields-control.sh \
      scripts/timer-control.sh scripts/lookout-control.sh scripts/h2-output-control.sh scripts/h2-refunds-control.sh \
      scripts/blocking-control.sh scripts/history-control.sh \
      scripts/ws-session-control.sh scripts/tls-control.sh scripts/tls-send-control.sh scripts/tls-links.py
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
    # Source checks need no build. The runner names the production lines that changed when one fails.
    if [[ $1 != runtime-proofs ]]; then roots+=(scripts/{future-cuts,ordered-set,shared-driver,observer-cuts,fair-queue,duty-proof,queue-proof,room-proof,token-proof,readiness-proof,premise-links,tls-links,children-proof,rights-proof,place-proof,closing-proof,scopes-proof,http-client-proof,http-server-proof,http-links,ws-links,gapclose-control}.py); fi
    python3 scripts/run-proofs.py "${roots[@]}"
    ;;
  all)
    bash "$0" stable
    bash "$0" proofs
    bash "$0" kani
    ;;
  extended)
    for suite in all models temporal comparison features; do bash scripts/check.sh "$suite"; done
    ;;
  *) echo "Usage: bash scripts/check.sh SUITE. The names are in this file and in scripts/ci-select.py." >&2; exit 2 ;;
esac
