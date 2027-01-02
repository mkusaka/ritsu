#!/usr/bin/env bash
# Run cargo-mutants for the night job on Linux with systemd, in a group of processes with a
# limit of memory. Names each mutation when it starts.
#
#     scripts/mutate.sh SOURCES TESTS PART/PARTS [--list]
#
# SOURCES is a space-separated list of source roots or exact .rs paths. TESTS and
# optional MUTATION_PACKAGES are comma-separated Cargo package names.
# scripts/mutation-gaps.py judges the results in mutants.out.
#
# A runner was lost once, probably to a mutation that allocated without end (see
# docs/checking.md), and left no log at all. So the limit has to protect the runner. A line in
# the log is only of use if it stays.
set -euo pipefail
cd "$(dirname "$0")/.."
limit=12G
args=(--no-shuffle --sharding "${MUTATION_SHARDING:-slice}" --shard "$3"
      -e 'kani_*.rs' -e '**/../**' --test-package "$2" --cargo-arg=--locked)
read -r -a sources <<< "$1"
for source in "${sources[@]}"; do
    if [[ $source == *.rs ]]; then
        args+=(-f "$source")
    else
        args+=(-f "$source.rs" -f "$source/**/*.rs")
    fi
done
names=${MUTATION_PACKAGES:-}
for name in ${names//,/ }; do args+=(-p "$name"); done
if [[ -n ${MUTATION_FEATURES:-} ]]; then args+=(--features "$MUTATION_FEATURES"); fi
case "${4:-}" in
    --list) exec cargo mutants "${args[@]}" --list --json ;;
    '') ;;
    *) echo 'Expected --list or no fourth argument' >&2; exit 2 ;;
esac

# Everything that starts in here counts together. The kernel ends the largest process, which
# is the test, and the others go on.
limited() {
    sudo -E systemd-run --quiet --scope --collect --uid="$(id -u)" --gid="$(id -g)" \
        -p MemoryMax=$limit -p MemorySwapMax=0 -p OOMPolicy=continue \
        env PATH="$PATH" HOME="$HOME" "$@"
}

# The limit has to be there, and must not end more than the process that is too large.
if ! limited bash -c '
    grep -q . "/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/memory.max"
    echo "Limit of memory: $(cat "/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/memory.max") bytes"
    code=0
    python3 -c "x = b\"x\" * (13 << 30)" || code=$?
    echo "A process that wants 13 GiB ended with $code"
    [ "$code" = 137 ]'; then
    echo "The limit of memory does not work" >&2
    exit 1
fi

# cargo-mutants tests only the mutated package without a mutation. A test of another one that always
# fails would then notice everything. So all of them run first as they will later, in a copy
# without .git. If they fail, there are no results and scripts/mutation-gaps.py says so.
test_args=(--locked --verbose)
for name in ${2//,/ }; do test_args+=("--package=$name"); done
if [[ -n ${MUTATION_FEATURES:-} ]]; then test_args+=(--features "$MUTATION_FEATURES"); fi
copy=$(mktemp -d)
trap 'rm -rf "$copy"' EXIT
git archive HEAD | tar -x -C "$copy"
if ! (cd "$copy" && limited timeout 600 cargo test --no-run "${test_args[@]}" &&
    limited timeout 400 cargo test "${test_args[@]}"); then
    echo "The tests fail without a mutation, so no mutation was tested" >&2
    exit 1
fi

# cargo-mutants opens a log for each mutation when it begins, and reports only the end.
announce() {
    local seen=" " file
    while sleep 1; do
        for file in mutants.out/log/*.log; do
            [[ -e $file && $seen != *" $file "* ]] || continue
            seen+="$file "
            echo "$(date -u +%T) begins ${file##*/}," \
                "$(free -m | awk '/^Mem/ {print $7}') MB of memory and" \
                "$(df -m --output=avail . | tail -1 | tr -d ' ') MB of disk left"
        done
    done
}
announce &
watcher=$!
trap 'kill "$watcher" 2>/dev/null || true; rm -rf "$copy"' EXIT

# Reuse the preflight build in the private copy rather than compile it again.
output=$PWD
code=0
(cd "$copy" && limited cargo mutants "${args[@]}" --in-place --output "$output" \
    --baseline skip --build-timeout 600 --timeout 400) || code=$?
# 2 and 3 are survivors and hangs, which the list decides about.
case $code in 0 | 2 | 3) ;; *) exit "$code" ;; esac
