#!/usr/bin/env bash
# Run the same public fixture against both trees and rehearse an exact single-cut revert.
set -euo pipefail
cd "$(dirname "$0")/.."
repo=$PWD
base=c6f7618eea4e5a1625e92a3e8e6f7f5fe8eaa4e6bec842135fef2f026f2e976a
candidate=$(git rev-parse HEAD)
probe=crates/ritsu/tests/public_rehearsal.rs
mkdir -p target
scratch=$(mktemp -d "$repo/target/public-rehearsal.XXXXXXXX")
clone=$scratch/rollback

git merge-base --is-ancestor "$base" "$candidate"
git clone --shared --no-checkout "$repo" "$clone"
git -C "$clone" remote remove origin
(
    cd "$clone"
    git switch --detach "$base"
    git read-tree --reset -u "$candidate"
    git -c user.name='Rollback rehearsal' -c user.email='rehearsal@example.invalid' commit -m 'Synthetic contiguous core adoption cut'
    swap=$(git rev-parse HEAD)
    test "$(git rev-parse 'HEAD^{tree}')" = "$(git rev-parse "$candidate^{tree}")"
    test -z "$(git status --porcelain)"
    git merge-base --is-ancestor "$base" "$swap"
    test -z "$(git rev-list --merges "$base..$swap")"
    git revert --no-commit "$base..$swap"
    test "$(git write-tree)" = "$(git rev-parse "$base^{tree}")"
    git diff --cached --exit-code "$base" --
    git diff --exit-code --
    echo "Rollback tree equals predecessor $base"
    CARGO_TARGET_DIR="$scratch/fixed-target" cargo +stable test --locked -p ritsu --test spawn --test shutdown
    cp "$repo/$probe" "$probe"
    CARGO_TARGET_DIR="$scratch/fixed-target" cargo +stable test --locked -p ritsu --test public_rehearsal -- --nocapture | tee "$scratch/fixed.log"
)
cargo +stable test --locked -p ritsu --test public_rehearsal -- --nocapture | tee "$scratch/shared.log"
for core in fixed shared; do
    grep '^REHEARSAL ' "$scratch/$core.log" > "$scratch/$core.trace"
    test "$(wc -l < "$scratch/$core.trace")" -eq 4
done
{ diff -u "$scratch/fixed.trace" "$scratch/shared.trace" || test "$?" -eq 1; } | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
grep -Fx 'REHEARSAL submission after waiter wake: accepted' "$scratch/fixed.trace"
grep -Fx 'REHEARSAL submission after waiter wake: Full' "$scratch/shared.trace"
