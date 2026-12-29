#!/usr/bin/env bash
# An empty take must leave publication possible. Mutate only a temporary copy.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
root=crates/verus-memory
mkdir -p .tools
tmp=$(mktemp -d .tools/slot-control.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/src" "$tmp/proofs"
cp "$root/proofs/publication.rs" "$tmp/proofs/"
cp "$root/src/transitions.rs" "$tmp/src/"
"$verus" "$tmp/proofs/publication.rs"

# Fail on source drift instead of silently skipping or broadening the mutation.
if ! awk '
    /fn take<T>\(/ { in_take = 1 }
    /fn close<T>\(/ { in_take = 0 }
    in_take && /^[[:space:]]*\*slot = Slot::Empty;[[:space:]]*$/ { removed++; next }
    { print }
    END { if (removed != 1) exit 1 }
' "$root/src/transitions.rs" > "$tmp/src/transitions.rs"; then
    echo 'Expected exactly one Empty restoration in take' >&2
    exit 1
fi

if "$verus" "$tmp/proofs/publication.rs" > "$tmp/mutant.log" 2>&1; then
    echo 'Verus accepted take without restoring Empty' >&2
    exit 1
fi
if ! grep -Fq 'error: postcondition not satisfied' "$tmp/mutant.log" ||
   ! grep -Fq 'Slot::Empty => *final(slot) == *old(slot) && out == Err::<T, _>(TryTakeError::Empty)' "$tmp/mutant.log"; then
    cat "$tmp/mutant.log" >&2
    exit 1
fi
echo 'Verus rejected the missing Empty restoration at the take postcondition.'

python3 scripts/mutate.py "$root/src/transitions.rs" "$tmp/src/transitions.rs" \
    '_ => Err(value),' 'Slot::Full(_) => { *slot = Slot::Full(value); Ok(()) }, _ => Err(value),'
if "$verus" "$tmp/proofs/publication.rs" >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq '*final(slot) == *old(slot) && out == Err::<(), T>(value)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected a slot push that claims a full cell'
