#!/usr/bin/env bash
# Check advisories, licenses, sources and duplicate versions of every lock file
# against deny.toml. Needs cargo-deny and network access for the advisories.
set -euo pipefail
cd "$(dirname "$0")/.."
result=0
for manifest in Cargo.toml perf/Cargo.toml crates/{ritsu,verus-memory}/loom/Cargo.toml fuzz/Cargo.toml; do
    echo "Checking $manifest"
    # The exceptions are shared, so not every lock file needs each of them.
    cargo deny --locked --config "$PWD/deny.toml" --manifest-path "$manifest" check \
        --allow license-exception-not-encountered --allow license-not-encountered \
        --allow unmatched-skip --allow unnecessary-skip || result=1
done
exit "$result"
