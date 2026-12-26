#!/usr/bin/env bash
# Compare only staging allocation policy. Build the eager control from
# the same sources in a temporary tree. Never patch a production checkout.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
target=${CARGO_TARGET_DIR:-"$PWD/perf/target"}
target=$(realpath -m "$target")
build() {
    cargo +stable build --release --locked --manifest-path "$1/perf/Cargo.toml" \
        --target-dir "$target" --features native-files --bin ring_start
    cp "$target/release/ring_start" "$tmp/$2"
}
build "$PWD" demand
tar --exclude=target -cf - Cargo.toml Cargo.lock crates perf/Cargo.toml perf/Cargo.lock perf/src |
    tar -C "$tmp" -xf -
python3 - "$tmp/crates/ritsu/src/uring/owner.rs" <<'PY'
import pathlib
import sys
path = pathlib.Path(sys.argv[1])
code = path.read_text()
old = """    let mut batch = Vec::new();
    let mut epoch = 0u64;
    let mut incoming = std::collections::VecDeque::new();"""
if code.count(old) != 1:
    sys.exit("Unexpected ring owner setup")
path.write_text(code.replace(old, """    let capacity = inbox.capacity().unwrap();
    let mut batch = Vec::with_capacity(capacity);
    let mut epoch = 0u64;
    let mut incoming = std::collections::VecDeque::with_capacity(capacity);"""))
PY
# The manifest paths differ. Cargo keeps distinct dependency fingerprints.
build "$tmp" eager
if cmp -s "$tmp/demand" "$tmp/eager"; then
    echo 'Identical benchmark binaries' >&2
    exit 1
fi
for variant in demand eager eager demand; do
    "$tmp/$variant" | sed "s/^ring_start,/ring_pair,$variant,/"
done
