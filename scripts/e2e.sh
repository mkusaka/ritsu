#!/usr/bin/env bash
# Require the intended failed transfer precondition, never a compilation error.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
model=crates/ritsu/proofs/e2e.rs
"$verus" "$model"
mkdir -p .tools
tmp=$(mktemp -d .tools/e2e.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/crates/ritsu/proofs"
ln -s "$PWD/crates/ritsu/proofs/permits.rs" "$tmp/crates/ritsu/proofs/permits.rs"
for dir in crates/ritsu/src crates/verus-async crates/verus-memory; do
    ln -s "$PWD/$dir" "$tmp/$dir"
done
sed '/Timing::InPoll | Timing::Parked => {/{n;/let _ = register/d;}' "$model" > "$tmp/$model"
if "$verus" "$tmp/$model" >"$tmp/log" 2>&1; then
    echo "Lost registration was accepted" >&2
    exit 1
fi
if ! grep -q 'precondition not satisfied' "$tmp/log" || ! grep -q 'deliver(&mut waiter' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: missing registration prevents wake delivery.'

# Mutate the actual runtime step in a private copy. The shared production
# source is never modified, even when checks run concurrently.
steps=crates/ritsu/src/dispatch_steps.rs
sed 's/\*slot = Some(job);/*slot = None;/' "$steps" >"$tmp/crates/ritsu/proofs/broken_steps.rs"
sed 's|../src/dispatch_steps.rs|broken_steps.rs|' "$model" >"$tmp/$model"
if "$verus" "$tmp/$model" >"$tmp/log" 2>&1; then
    echo "Lost pending job was accepted" >&2
    exit 1
fi
if ! grep -q 'postcondition not satisfied' "$tmp/log" || ! grep -Fq 'fn finish_pending<T>' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Negative control passed: omitting slot restoration loses a pending job.'
