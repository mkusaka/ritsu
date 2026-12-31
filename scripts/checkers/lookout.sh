#!/usr/bin/env bash
# Manual comparison: requires both experimental revisions in the object store.
set -euo pipefail
cd "$(dirname "$0")/../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cp scripts/checkers/lookout.rs "$tmp/"
cargo +stable build --locked -p loom
paths=()
while IFS= read -r dir; do paths+=(-L "$dir"); done < <(
    find "${CARGO_TARGET_DIR:-target}/debug" -type d \( -name out -o -name deps \)
)
compile() {
    rustc +stable --test --edition=2021 "${paths[@]}" --extern "loom=${CARGO_TARGET_DIR:-target}/debug/libloom.rlib" "$@" "$tmp/lookout.rs" -o "$tmp/check"
}
reject() {
    if "$tmp/check" >"$tmp/log" 2>&1 || ! grep -F 'retry renewed fast mode' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
}
source=crates/ritsu-core-proto/src/runtime/arming.rs
git show "5dd71570^:$source" > "$tmp/arming.rs"
compile --cfg parent
reject
git show "5dd71570:$source" > "$tmp/arming.rs"
compile
"$tmp/check" --nocapture
python3 scripts/mutate.py "$tmp/arming.rs" "$tmp/arming.rs" ' && !self.confirming;' ';'
compile
reject
