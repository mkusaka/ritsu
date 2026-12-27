#!/usr/bin/env bash
# Run visibility, standard storage and isolated weak groups independently.
set -euo pipefail
cd "$(dirname "$0")/.."
test -x "${IRC11_VERUS:?Set IRC11_VERUS to the weak-memory verifier}"
mkdir -p .tools
logs=$(mktemp -d .tools/weak-jobs.XXXXXXXX)
trap 'rm -rf "$logs"' EXIT
jobs=()
share=${RITSU_WEAK_SHARD-all}
case "$share" in
    all|even|odd) ;;
    *) echo "Unknown weak shard: $share" >&2; exit 2 ;;
esac
bash scripts/memory.sh "$share" >"$logs/visibility" 2>&1 &
visibility=$!
jobs+=(visibility)
# In CI these run as the suite storage-controls.
if [[ $share == all ]]; then
    env -u IRC11_VERUS bash crates/verus-memory/check-controls.sh >"$logs/storage" 2>&1 &
    storage=$!
    jobs+=(storage)
fi
(
    python3 scripts/test-weak-storage.py
    python3 scripts/weak_storage.py
) >"$logs/weak_storage" 2>&1 &
weak_storage=$!
status=0
for job in "${jobs[@]}" weak_storage; do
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
