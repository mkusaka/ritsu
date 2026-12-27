#!/usr/bin/env bash
# Find dependencies that no source file uses, dependencies in the wrong section
# and source files outside every module tree, in every workspace. Needs
# cargo-shear 1.14 or newer. Put an exception with its reason in the manifest,
# under [package.metadata.cargo-shear]. An exception that hides nothing fails.
set -euo pipefail
cd "$(dirname "$0")/.."
result=0
while read -r lock; do
    echo "Checking ${lock%lock}toml"
    cargo shear --locked --deny-warnings "$(dirname "$lock")" || result=1
done < <(git ls-files Cargo.lock '*/Cargo.lock')
exit "$result"
