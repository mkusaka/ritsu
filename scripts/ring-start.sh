#!/usr/bin/env bash
# Both policies use the same release binary and alternate order per round.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo +stable run --manifest-path perf/Cargo.toml --release --locked --features native-files --bin ring_start
