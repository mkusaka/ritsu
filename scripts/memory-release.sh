#!/usr/bin/env bash
# Compare the same release fixture with the actual test macro absent or gated off.
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cat >"$work/probe.rs" <<'RS'
#[cfg(all(test, feature = "memory-check"))]
use scopebudget::{assert_copy_budget, assert_heap, heap::{Allocator, Limits}, Level, Scope, Verdict};
#[cfg(all(test, feature = "memory-check"))]
#[global_allocator]
static HEAP: Allocator = Allocator;

#[inline(never)]
fn operation(n: u64) -> u64 {
    let work = || std::hint::black_box(n).wrapping_add(1);
    #[cfg(all(test, feature = "memory-check"))]
    let result = assert_heap!(Scope::new("release fixture", Level::Deny), Limits::NO_ALLOC, {
        let (value, copy) = assert_copy_budget!(Scope::new("unlinked", Level::Allow), 0, 0, { work() });
        assert_eq!(copy, Verdict::Inconclusive);
        value
    }).0;
    #[cfg(not(all(test, feature = "memory-check")))]
    let result = work();
    result
}

fn main() { assert_eq!(operation(41), 42); }
#[cfg(all(test, feature = "memory-check"))]
#[test]
fn armed() {
    main();
    let actually_measured = scopebudget::heap::count(|| std::hint::black_box(Box::new(41)));
    assert_eq!(actually_measured.1.calls(), 1);
}
RS
args=(+stable --edition 2021 -O --crate-name memory_release "$work/probe.rs" -o "$work/probe")
for arm in normal gated; do
    set --
    if [[ $arm == gated ]]; then set -- --cfg 'feature="memory-check"'; fi
    rustc "${args[@]}" "$@"
    "$work/probe"
    nm "$work/probe" | LC_ALL=C sort >"$work/$arm.symbols"
    objdump -d "$work/probe" >"$work/$arm.code"
done
cmp "$work/normal.symbols" "$work/gated.symbols"
cmp "$work/normal.code" "$work/gated.code"
if grep -Eq '(scopebudget|memory_release.*HEAP)' "$work/gated.symbols"; then
    echo 'test allocator symbol found in the normal release binary' >&2
    exit 1
fi
rustc +stable --edition 2021 -O --crate-name scopebudget --crate-type rlib --cfg 'feature="copy"' \
    crates/scopebudget/src/lib.rs -o "$work/libscopebudget.rlib"
rustc "${args[@]}" --extern "scopebudget=$work/libscopebudget.rlib" --cfg 'feature="memory-check"' --test
"$work/probe" --exact armed
echo 'normal release symbols and instructions identical; optimized test meter active'
