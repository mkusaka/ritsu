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
  *) echo "Usage: bash scripts/check.sh [fast|stable|proofs|all]" >&2; exit 2 ;;
esac
