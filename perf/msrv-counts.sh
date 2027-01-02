#!/usr/bin/env bash
# Linux: compare the same checked workload and lockfile across compilers and source trials.
set -euo pipefail
base=$1
shift
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export CARGO_INCREMENTAL=0 CARGO_PROFILE_RELEASE_DEBUG=0
export RUSTFLAGS="--remap-path-prefix=$work=trial -C force-unwind-tables=yes"
for arm in old new "$@"; do
    compiler=1.101.0
    ref=$arm
    case "$arm" in
        old) compiler=1.95.0; ref=$base ;;
        new) ref=$base ;;
    esac
    sha=$(git rev-parse --verify --end-of-options "$ref^{commit}")
    printf '# %s %s %s\n' "$arm" "$sha" "$(rustc +"$compiler" -Vv | tr '\n' ' ')"
    mkdir "$work/source"
    # Use extraction times so that Cargo detects changed sources in a reused target dir.
    git archive "$sha" | tar -xmf - -C "$work/source"
    # All arms use the base benchmark and its lockfile.
    git archive "$base" perf/connmem | tar -xmf - -C "$work/source"
    for mode in cost-map cost-counts; do
        cargo +"$compiler" rustc --release --locked --no-default-features --features "$mode" \
            --manifest-path "$work/source/perf/connmem/Cargo.toml" --target-dir "$work/target-$compiler" \
            --bin cost-work -- -C relocation-model=static -C link-arg=-no-pie >&2
        cp "$work/target-$compiler/release/cost-work" "$work/$arm-$mode"
    done
    rm -rf "$work/source"
    strip -o "$work/stripped" "$work/$arm-cost-map"
    printf '# stripped SHA-256: %s\n' "$(sha256sum "$work/stripped" | cut -d' ' -f1)"
    printf 'size\t%s\t%s\t%s\n' "$arm" "$(wc -c < "$work/stripped")" \
        "$(size -A "$work/stripped" | awk '$1 == ".text" {print $2}')"
done

# Reverse process order in the middle round. Include a second label for the same new binary.
cp "$work/new-cost-map" "$work/control-cost-map"
cp "$work/new-cost-counts" "$work/control-cost-counts"
arms=(old new "$@" control)
for round in 1 2 3; do
    for ((i=0; i<${#arms[@]}; i++)); do
        arm=${arms[i]}
        if ((round == 2)); then arm=${arms[${#arms[@]}-1-i]}; fi
        for op in channel timer spawn host h1; do
            for n in 300 600; do
                args=(ritsu "$op" "$n")
                ok="ok,ritsu,$op,$n"
                result=$(timeout 90 valgrind --quiet --tool=callgrind --error-exitcode=97 \
                    --callgrind-out-file="$work/cg" "$work/$arm-cost-map" "${args[@]}")
                test "$result" = "$ok"
                ir=$(awk '$1 == "summary:" && $2 > 0 {print $2}' "$work/cg")
                test "$ir" -gt 0
                result=$(timeout 90 "$work/$arm-cost-counts" "${args[@]}")
                grep -qxF "$ok" <<< "$result"
                alloc=$(awk -F, '$2 == "allocations" {print $3}' <<< "$result")
                realloc=$(awk -F, '$2 == "reallocations" {print $3}' <<< "$result")
                test "$alloc" -ge 0 && test "$realloc" -ge 0
                printf 'counts\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
                    "$arm" "$round" "$op" "$n" "$ir" "$alloc" "$realloc"
            done
        done
    done
done
