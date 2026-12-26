#!/usr/bin/env bash
# Reject a driver that treats an out-of-range count as a successful read.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
mkdir -p .tools
tmp=$(mktemp -d .tools/buffer.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/crates/ritsu/proofs"
ln -s "$PWD/crates/verus-memory" "$tmp/crates/verus-memory"
ln -s "$PWD/crates/ritsu/src" "$tmp/crates/ritsu/src"
model=crates/ritsu/proofs/files.rs
"$verus" "$model"
sed 's/n <= initialized(&buffer)/n >= initialized(\&buffer)/' crates/ritsu/src/buffer_steps.rs >"$tmp/crates/ritsu/proofs/broken.rs"
sed 's|../src/buffer_steps.rs|broken.rs|' "$model" >"$tmp/$model"
if "$verus" "$tmp/$model" >"$tmp/log" 2>&1; then
    echo "Invalid completion length was accepted" >&2
    exit 1
fi
if ! grep -Fq 'postcondition not satisfied' "$tmp/log" || ! grep -Fq 'fn checked_buffer' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo "Negative control passed: a completion cannot exceed initialized length."

model=crates/ritsu/proofs/readiness.rs
sed 's/Some(e) => Err(e), None => Ok(())/Some(_) => Ok(()), None => Ok(())/' \
    crates/ritsu/src/io/readiness_steps.rs >"$tmp/crates/ritsu/proofs/broken.rs"
sed 's|../src/io/readiness_steps.rs|broken.rs|' "$model" >"$tmp/$model"
if "$verus" "$tmp/$model" >"$tmp/log" 2>&1 ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq 'out==match $failure' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected retrying EINTR after driver failure'
