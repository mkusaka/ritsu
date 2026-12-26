#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
# Separate the graph compiled into Linux applications from test and
# comparison engines. This host check makes no claim about other targets.
# ritsu-compat adapts other ecosystems on purpose and is not part of the core.
for mode in default all dev comparison; do
    args=(--workspace --exclude ritsu-compat --edges normal)
    case "$mode" in
        all) args+=(--all-features) ;;
        dev) args=(--workspace --exclude ritsu-compat --all-features --edges normal,build,dev) ;;
        comparison) args=(--manifest-path perf/Cargo.toml --edges normal) ;;
    esac
    graph=$(cargo +stable tree --locked --prefix none "${args[@]}" | awk 'NF { print $1, $2 }' | sort -u)
    echo "Dependency graph for $mode"
    printf '%s\n' "$graph"
    if [[ $mode == comparison ]]; then
        for engine in tokio smol async-task async-io async-lock async-channel concurrent-queue; do
            grep -q "^$engine " <<<"$graph" || exit 1
        done
    elif [[ $(uname -s) == Linux ]] && grep -E '^(async-task|async-executor|async-channel|async-lock|async-io|concurrent-queue|event-listener|smol|tokio|tokio-uring) ' <<<"$graph"; then
        echo 'Unexpected Linux runtime dependency' >&2
        exit 1
    fi
done
apple=$(cargo +stable tree --locked --target aarch64-apple-darwin -p ritsu --edges normal --prefix none)
if grep -E '^(async-io|tokio|smol) ' <<<"$apple"; then
    echo 'Unexpected macOS runtime dependency' >&2
    exit 1
fi
