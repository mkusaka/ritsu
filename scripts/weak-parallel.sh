#!/usr/bin/env bash
# Separate workspaces for the two mutation suites. Report both exit
# codes even if one suite fails before the other has built its inputs.
set -euo pipefail
cd "$(dirname "$0")/.."
test -x "${IRC11_VERUS:?Set IRC11_VERUS to the weak-memory verifier}"
mkdir -p .tools
logs=$(mktemp -d .tools/weak-jobs.XXXXXXXX)
trap 'rm -rf "$logs"' EXIT
bash scripts/memory.sh >"$logs/visibility" 2>&1 &
visibility=$!
bash crates/verus-memory/check-controls.sh >"$logs/storage" 2>&1 &
storage=$!
status=0
for job in visibility storage; do
    code=0
    wait "${!job}" || code=$?
    echo "::group::$job (exit $code)"
    cat "$logs/$job"
    echo "::endgroup::"
    if ((code != 0)); then
        echo "::error::$job checks failed ($code)"
        status=1
    fi
done
exit "$status"
