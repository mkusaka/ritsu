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
# Check the core separately to rule out feature unification with tools.
for target in x86_64-unknown-linux-gnu aarch64-apple-darwin x86_64-pc-windows-msvc; do
    for mode in default all; do
        args=(-p ritsu --target "$target" --edges normal --prefix none)
        if [[ $mode == all ]]; then args+=(--all-features); fi
        graph=$(cargo +stable tree --locked "${args[@]}" | awk 'NF { print $1 }' | sort -u)
        echo "Core graph: $target $mode"
        printf '%s\n' "$graph"
        # The Windows fallback still brings its own transitive queue.
        forbidden='async-task|async-executor|tokio|tokio-uring|smol'
        if [[ $target != *windows* ]]; then
            forbidden+='|async-io|async-channel|async-lock|concurrent-queue|event-listener'
        fi
        # Checkers belong to ritsu-check, which compiles these sources itself.
        forbidden+='|loom|shuttle|proptest'
        if grep -Ex "($forbidden)" <<<"$graph"; then
            echo "Unexpected runtime in $target $mode" >&2
            exit 1
        fi
        if [[ $mode == all && $target == *linux* ]]; then
            grep -Fxq io-uring <<<"$graph"
        elif grep -Fxq io-uring <<<"$graph"; then
            echo "Ring backend leaked into $target $mode" >&2
            exit 1
        fi
    done
done

# hyper uses channels of Tokio. Its runtime, sockets and timers must not come along.
graph=$(cargo +stable tree --locked -p ritsu-compat --features hyper --edges normal --prefix none -f '{p} [{f}]')
echo 'Graph of ritsu-compat with hyper'
printf '%s\n' "$graph"
grep -q '^tokio .*\[default,sync\]' <<<"$graph"
if grep -E '^(mio|tokio-util) ' <<<"$graph"; then
    echo 'Unexpected part of Tokio' >&2
    exit 1
fi

for lib in verus-async verus-memory; do
    graph=$(cargo +stable tree --locked -p "$lib" --all-features --target all \
        --edges normal,build --prefix none | awk 'NF { print $1 }' | sort -u)
    if [[ $graph != "$lib" ]]; then
        echo "Review new $lib dependencies: $graph" >&2
        exit 1
    fi
done
