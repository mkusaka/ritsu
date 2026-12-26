#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo +stable build --locked --release --manifest-path perf/Cargo.toml
taskset -c "${CPU:-0}" perf/target/release/ritsu-perf
