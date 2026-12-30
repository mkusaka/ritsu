#!/usr/bin/env bash
# Run with standalone Kani. Keep the bad pointer and all build products in a copy.
set -euo pipefail
cd "$(dirname "$0")/../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cell=crates/ritsu-core-proto/src/task/cell.rs
for source in "$cell" crates/ritsu/src/sys/native.rs scripts/checkers/task_cell.rs; do
    mkdir -p "$tmp/$(dirname "$source")"
    cp "$source" "$tmp/$source"
done
check() {
    (cd "$tmp" && kani --output-format terse scripts/checkers/task_cell.rs)
}
check
python3 scripts/mutate.py "$cell" "$tmp/$cell" '&mut *value' '&mut *value.add(1)'
if check >"$tmp/result" 2>&1 || ! grep -Ei 'out of bounds|outside object|pointer out of bounds' "$tmp/result"; then
    cat "$tmp/result" >&2
    exit 1
fi
