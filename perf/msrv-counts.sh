#!/usr/bin/env bash
# Linux: compare the same checked workload and lockfile across compilers and source trials.
set -euo pipefail
base=$1
shift
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export CARGO_INCREMENTAL=0 CARGO_PROFILE_RELEASE_DEBUG=0
export RUSTFLAGS="--remap-path-prefix=$work=trial -C force-unwind-tables=yes"
spawn=${MSRV_SPAWN:-0}
arms=(old new "$@")
cores=(ritsu)
ops=(channel timer spawn host h1)
if [[ $spawn == 1 ]]; then
    arms=(old 1.96.0 1.97.0 1.98.0 1.99.0 1.100.0 new unhinted-old unhinted)
    for trial; do arms+=("old-$trial" "$trial"); done
    cores+=(proto-lazy)
    ops=(spawn)
    mkdir -p msrv-asm
fi
for arm in "${arms[@]}"; do
    compiler=1.101.0
    ref=$arm
    case "$arm" in
        old|unhinted-old) compiler=1.95.0; ref=$base ;;
        new|unhinted) ref=$base ;;
        1.*) compiler=$arm; ref=$base ;;
        old-*) compiler=1.95.0; ref=${arm#old-} ;;
    esac
    sha=$(git rev-parse --verify --end-of-options "$ref^{commit}")
    printf '# %s %s %s\n' "$arm" "$sha" "$(rustc +"$compiler" -Vv | tr '\n' ' ')"
    mkdir "$work/source"
    # Use extraction times so that Cargo detects changed sources in a reused target dir.
    git archive "$sha" | tar -xmf - -C "$work/source"
    # All arms use the base benchmark and its lockfile.
    git archive "$base" perf/connmem | tar -xmf - -C "$work/source"
    if [[ $arm == unhinted* ]]; then
        python3 - "$work/source/perf/connmem/src/bin/cost_work.rs" <<'PY'
from pathlib import Path
import sys

path = Path(sys.argv[1])
source = path.read_text()
needle = '    #[inline(never)]\n    async fn spawn_join('
assert source.count(needle) == 1
path.write_text(source.replace(needle, '    async fn spawn_join('))
PY
    fi
    mkdir -p "$work/$arm"
    for mode in cost-map cost-counts; do
        cargo +"$compiler" rustc --release --locked --no-default-features --features "$mode" \
            --manifest-path "$work/source/perf/connmem/Cargo.toml" --target-dir "$work/target-$compiler" \
            --bin cost-work -- -C relocation-model=static -C link-arg=-no-pie >&2
        cp "$work/target-$compiler/release/cost-work" "$work/$arm/$mode"
    done
    rm -rf "$work/source"
    mv "$work/$arm/cost-map" "$work/$arm/cost-work"
    strip -o "$work/stripped" "$work/$arm/cost-work"
    printf '# stripped SHA-256: %s\n' "$(sha256sum "$work/stripped" | cut -d' ' -f1)"
    printf 'size\t%s\t%s\t%s\n' "$arm" "$(wc -c < "$work/stripped")" \
        "$(size -A "$work/stripped" | awk '$1 == ".text" {print $2}')"
done

# Reverse process order in the middle round. Include a second label for the same new binary.
mkdir "$work/control"
cp "$work/new/cost-work" "$work/new/cost-counts" "$work/control/"
arms+=(control)
for round in 1 2 3; do
    for ((i=0; i<${#arms[@]}; i++)); do
        arm=${arms[i]}
        if ((round == 2)); then arm=${arms[${#arms[@]}-1-i]}; fi
        for core in "${cores[@]}"; do
            for op in "${ops[@]}"; do
                for n in 300 600; do
                    args=("$core" "$op" "$n")
                    ok="ok,$core,$op,$n"
                    cg="$work/cg"
                    options=()
                    cell=$op
                    if [[ $spawn == 1 ]]; then
                        cg="$work/$arm/$core.$round.$n.cg"
                        options=(--dump-instr=yes)
                        cell=$core
                    fi
                    result=$(timeout 90 valgrind --quiet --tool=callgrind --error-exitcode=97 \
                        "${options[@]}" --callgrind-out-file="$cg" "$work/$arm/cost-work" "${args[@]}")
                    test "$result" = "$ok"
                    ir=$(awk '$1 == "summary:" && $2 > 0 {print $2}' "$cg")
                    test "$ir" -gt 0
                    result=$(timeout 90 "$work/$arm/cost-counts" "${args[@]}")
                    grep -qxF "$ok" <<< "$result"
                    alloc=$(awk -F, '$2 == "allocations" {print $3}' <<< "$result")
                    realloc=$(awk -F, '$2 == "reallocations" {print $3}' <<< "$result")
                    test "$alloc" -ge 0 && test "$realloc" -ge 0
                    printf 'counts\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
                        "$arm" "$round" "$cell" "$n" "$ir" "$alloc" "$realloc"
                done
            done
        done
    done
done
if [[ $spawn == 1 ]]; then
    python3 "$(dirname "$0")/msrv-functions.py" "$work" msrv-asm | tee msrv-functions.tsv
fi
