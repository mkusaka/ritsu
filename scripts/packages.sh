#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

# The isolated consumer resolves offline. Warm optional dependencies on fresh runners.
if [[ -n ${CI:-} ]]; then
  cargo +stable fetch --locked --target "$(rustc +stable -vV | awk '/^host:/ {print $2}')"
fi

# Regular copies also work on Windows checkouts without symlink support.
users=(ritsu ritsu-http-proto ritsu-http ritsu-tls ritsu-ws ritsu-compat)
for crate in "${users[@]}"; do
  files=$(cargo +stable package --locked --offline --allow-dirty --list -p "$crate")
  for file in LICENSE-MIT LICENSE-APACHE README.md; do
    grep -Fxq "$file" <<<"$files" || { echo "$crate: missing $file in package" >&2; exit 1; }
  done
  cmp LICENSE-MIT "crates/$crate/LICENSE-MIT"
  cmp LICENSE-APACHE "crates/$crate/LICENSE-APACHE"
  echo "$crate: LICENSE-MIT LICENSE-APACHE README.md"
done

python3 scripts/consumer.py "${users[@]}"
