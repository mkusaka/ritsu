#!/usr/bin/env bash
# Check advisories, licenses, sources and duplicate versions of every lock file
# against deny.toml. Needs cargo-deny and network access for the advisories.
set -euo pipefail
cd "$(dirname "$0")/.."
result=0
while read -r lock; do
    manifest=${lock%lock}toml
    echo "Checking $manifest"
    # The exceptions are shared, so not every lock file needs each of them.
    cargo deny --locked --config "$PWD/deny.toml" --manifest-path "$manifest" check \
        --allow license-exception-not-encountered --allow license-not-encountered \
        --allow unmatched-skip --allow unnecessary-skip || result=1
done < <(git ls-files Cargo.lock '*/Cargo.lock')
exit "$result"
