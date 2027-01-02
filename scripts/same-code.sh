#!/usr/bin/env bash
# Show that a change leaves the machine code of a normal build alone.
#   bash scripts/same-code.sh BASE [proto]
# builds one small release program (or the prototype echo server) with the sources of BASE and with the working
# tree, at the same path, and compares symbols and instructions. Addresses are
# masked and constants are kept. Moved source lines only change the panic
# locations in the data, which are not compared.
set -euo pipefail
cd "$(dirname "$0")/.."
base=${1:?usage: same-code.sh BASE [proto]}
subject=${2:-}
hint=(--same-code)
if [[ $subject == proto ]]; then
    hint=(--manifest-path perf/baseline/Cargo.toml --features proto --bin server)
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/app/src"
cp Cargo.lock "$work/app/"
cp scripts/fixtures/same-code.toml "$work/app/Cargo.toml"
cp scripts/fixtures/same-code.rs "$work/app/src/main.rs"
addresses() {
    if [[ $(uname -sm) == 'Darwin arm64' ]]; then
        # ADRP and its consumer encode one address across two instructions.
        python3 scripts/macho-addresses.py "$1"
    else
        cat
    fi
}
build() {
    find "$work/repo/crates" -name '*.rs' -exec touch {} +
    local program="$work/app/target/release/app"
    if [[ ${subject:-} == proto ]]; then
        cargo +stable build --manifest-path "$work/repo/perf/baseline/Cargo.toml" --target-dir "$work/target" --locked --release --quiet --features proto --bin server
        program="$work/target/release/server"
    else
        (cd "$work/app" && cargo +stable build --release --quiet)
    fi
    nm "$program" >"$work/$1.names"
    nm -C "$program" >"$work/$1.demangled"
    awk '{ print $NF }' "$work/$1.names" | sort >"$work/$1.symbols"
    objdump -d --no-show-raw-insn "$program" | addresses "$program" | sed -E '/file format/d
        s/^ *[0-9a-f]+:?//; s/([^#])0x[0-9a-f]+/\1ADDRESS/g
        s/<[^>]*\+ADDRESS>/<RELATIVE>/g; s/; .*//' >"$work/$1.instructions"
}
mkdir "$work/repo"
git archive "$base" | tar x -C "$work/repo"
build before
rm -rf "$work/repo"
mkdir "$work/repo"
git ls-files -co --exclude-standard | tar c -T - | tar x -C "$work/repo"
build after
result=0
changed=
for kind in instructions symbols; do
    if diff "$work/before.$kind" "$work/after.$kind" >"$work/diff"; then
        echo "$kind: $(wc -l <"$work/after.$kind") lines, identical"
    else
        echo "$kind: $(grep -c '^[<>]' "$work/diff") lines differ"
        head -20 "$work/diff"
        result=1
        if [[ -z "$changed" && $kind == instructions ]]; then
            # A deleted range has no after-side instructions to attribute.
            read -r side row < <(awk '/^[0-9]/ { n=$0; if (n ~ /d/) { sub(/[,d].*/, "", n); print "before", n }
              else { sub(/^.*[ac]/, "", n); sub(/,.*/, "", n); print "after", n } exit }' "$work/diff")
            changed=$(awk -v row="$row" 'NR <= row && /^ *<.*>:$/ { sub(/^ *</, ""); sub(/>:$/, ""); name=$0 } END {print name}' "$work/$side.instructions")
        elif [[ -z "$changed" ]]; then
            side=after
            changed=$(awk '/^[<>] _+R(N|I|X|C)|^[<>] _+ZN/ { print $2; exit }' "$work/diff")
            if [[ -n "$changed" ]] && ! grep -Fq " $changed" "$work/after.names"; then side=before; fi
        fi
    fi
done
if [[ $result == 1 ]]; then
    if [[ -n "$changed" ]]; then
        address=$(awk -v name="$changed" '$NF == name { print $1; exit }' "$work/$side.names")
        name=$(awk -v address="$address" 'address != "" && $1 == address { print substr($0, index($0, $3)); exit }' "$work/$side.demangled")
        printf 'Inspect the first changed function: python3 scripts/ir-debug.py'; printf ' %q' "${hint[@]}" --against "$base" -- "${name:-$changed}"; printf '\n'
    else
        printf 'Inspect the changed symbols: python3 scripts/ir-debug.py'; printf ' %q' "${hint[@]}" --against "$base" --list; printf '\n'
    fi
fi
exit "$result"
