#!/usr/bin/env bash
# Preserve a separate build path for every arm and host in the paired screens.
set -euo pipefail

case "$1" in
  build)
    benchmark=$2 hosts=$3 arch=$4
    test "$(uname -m)" = "$arch"
    for rev in "$CANDIDATE" "$PRESENT"; do [[ "$rev" =~ ^[0-9a-f]{64}$ ]]; done
    git merge-base --is-ancestor "$PRESENT" "$CANDIDATE"
    case "$benchmark" in
      h2bench) src=perf/receive ;;
      h1_screen|ws_screen) src=perf/connmem ;;
      *) exit 2 ;;
    esac
    mkdir -p screen-binaries
    { git rev-parse HEAD "$CANDIDATE" "$PRESENT"; rustc "+$SCREEN_RUST" -Vv; } > screen-binaries/compiler.txt
    for host in $(seq "$hosts"); do
      out="screen-binaries/$host"
      mkdir -p "$out"
      for arm in present candidate present2 candidate2; do
        case "$arm" in
          candidate*) rev=$CANDIDATE ;;
          present*) rev=$PRESENT ;;
        esac
        tree="control/$host-$arm-src"
        target="screen-target/$host-$arm"
        mkdir -p "$tree"
        git archive "$rev" | tar -x -C "$tree"
        mkdir -p "$tree/$src/src/bin"
        if [[ "$benchmark" == h2bench ]]; then
          cp "$src"/Cargo.{toml,lock} "$tree/$src/"
          rm -rf "$tree/$src/src/bin/h2bench"
          cp -R "$src/src/bin/h2bench" "$src/src/bin/h2bench.rs" "$tree/$src/src/bin/"
        else
          cp "$src/src/bin/$benchmark.rs" "$tree/$src/src/bin/"
        fi
        cargo "+$SCREEN_RUST" build --release --locked --manifest-path "$tree/$src/Cargo.toml" \
          --bin "$benchmark" --target-dir "$PWD/$target"
        cp "$target/release/$benchmark" "$out/$arm"
        rm -rf "$target"
      done
      if [[ ${HISTORICAL_H1:-false} == true ]]; then
        # The historical serve control lacks unrelated fixture capabilities.
        # Each archive uses its own lock; the active registry pins and features must match.
        registry() {
          cargo "+$SCREEN_RUST" tree --locked --edges normal,build --prefix none --no-dedupe \
            --format '{p}|{f}' --manifest-path "$1/Cargo.toml" \
            | awk -F '|' '$1 !~ / \(/' | LC_ALL=C sort -u
        }
        registry "control/$host-candidate-src/$src" > "$out/candidate-registry"
        registry "control/$host-present-src/$src" > "$out/present-registry"
        diff -u "$out/present-registry" "$out/candidate-registry"
      else
        cmp "control/$host-candidate-src/$src/Cargo.lock" "control/$host-present-src/$src/Cargo.lock"
      fi
      (cd "$out" && sha256sum present candidate present2 candidate2 > SHA256SUMS)
      rm -rf control/"$host"-{present,candidate,present2,candidate2}-src
    done
    # The larger dictionary compresses repeated bytes across distinct builds.
    tar -cJf screen-binaries.tar.xz -C screen-binaries .
    ;;
  unpack)
    host=$2 arch=$3
    test "$(uname -m)" = "$arch"
    tar -xJf screen-binaries.tar.xz "./$host" ./compiler.txt
    mv "$host" control
    (cd control && sha256sum --strict --check SHA256SUMS)
    mkdir -p results
    { cat compiler.txt; uname -srm; lscpu; taskset -pc $$; cat control/SHA256SUMS; } > results/environment.txt
    ;;
  *) exit 2 ;;
esac
