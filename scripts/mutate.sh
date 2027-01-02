#!/usr/bin/env bash
# Run cargo-mutants for the night job on Linux with systemd, in a group of processes with a
# limit of memory. Names each mutation when it starts.
#
#     scripts/mutate.sh SOURCES TESTS PART/PARTS [--list]
#
# SOURCES is a space-separated list of source roots or exact .rs paths. MUTATION_FEATURES is
# passed to Cargo for both the unmutated tests and the mutants. mutation-gaps.py judges mutants.out.
#
# A runner was lost once, probably to a mutation that allocated without end (see
# docs/checking.md), and left no log at all. So the limit has to protect the runner. A line in
# the log is only of use if it stays.
set -euo pipefail
cd "$(dirname "$0")/.."
limit=12G
features=()
if [[ -n ${MUTATION_FEATURES:-} ]]; then features=(--features "$MUTATION_FEATURES"); fi
files=()
read -r -a sources <<< "$1"
for source in "${sources[@]}"; do
    if [[ $source == *.rs ]]; then
        files+=(-f "$source")
    else
        files+=(-f "$source.rs" -f "$source/**/*.rs")
    fi
done
# Kani-only and #[path] imports outside the source roots do not belong to this area.
args=(--no-shuffle --sharding "${MUTATION_SHARDING:-slice}" --shard "$3"
      "${files[@]}" -e 'kani_*.rs' -e '**/../**' --test-package "$2"
      "${features[@]}" --cargo-arg=--locked)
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
packages=()
for name in ${2//,/ }; do packages+=("--package=$name"); done
copy=$(mktemp -d)
git archive HEAD | tar -x -C "$copy"
if ! (cd "$copy" && limited cargo test --locked --no-run --verbose "${packages[@]}" "${features[@]}" &&
    limited timeout 400 cargo test --locked --verbose "${packages[@]}" "${features[@]}"); then
    echo "The tests fail without a mutation, so no mutation was tested" >&2
    exit 1
fi
rm -rf "$copy"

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
trap 'kill $watcher' EXIT

# All tests need up to 180 seconds. A limit close to that would hide survivors as hangs.
code=0
limited cargo mutants "${args[@]}" --timeout 400 || code=$?
# 2 and 3 are survivors and hangs, which the list decides about.
case $code in 0 | 2 | 3) ;; *) exit "$code" ;; esac
