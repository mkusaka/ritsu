#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
case "${1:-all}" in
  fast)
    cargo +ohm check --workspace --all-targets --locked
    cargo +ohm nextest run --workspace --locked
    ;;
  stable)
    cargo +stable fmt --all -- --check
    cargo +stable clippy --workspace --all-targets --locked -- -D warnings
    cargo +stable nextest run --workspace --locked
    cargo +stable test --workspace --doc --locked
    cargo +stable run --locked --example hello -p ritsu
    cargo +stable run --locked --example roundtrip -p ritsu
    cargo +stable run --locked --example counter -p ritsu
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
    ;;
  temporal)
    bash scripts/temporal.sh
    bash scripts/slot-control.sh
    ;;
  proofs)
    for model in crates/*/proofs/*.rs; do
      echo "Checking $model"
      "${VERUS:-.tools/verus-x86-linux/verus}" "$model"
    done
    ;;
  all)
    bash "$0" stable
    bash "$0" proofs
    ;;
  extended)
    for suite in all models temporal comparison; do bash scripts/check.sh "$suite"; done
    ;;
  *) echo "Usage: bash scripts/check.sh [fast|stable|proofs|models|temporal|comparison|all|extended]" >&2; exit 2 ;;
esac
