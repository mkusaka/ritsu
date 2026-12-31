#!/usr/bin/env bash
# Prove the same two monotone END_STREAM bits as streams/rules.rs, not delivery.
set -euo pipefail
cd "$(dirname "$0")/../.."
root=$PWD
bin=$root/.tools/deductive/aeneas
export PATH="$bin:$bin/usr/bin:$PATH" RUSTUP_HOME="$bin/rustup"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
if [[ $(uname) == Linux ]]; then
    export OCAMLPATH=$bin/usr/lib/ocaml
    export COQLIB=$OCAMLPATH/coq COQCORELIB=$OCAMLPATH/coq-core
    # The private Coq packages do not install a system findlib configuration.
    export OCAMLFIND_CONF=$work/ocamlfind.conf
    printf 'path = "%s"\n' "$OCAMLPATH" > "$OCAMLFIND_CONF"
fi
cd "$work"
source_file=$root/crates/ritsu-http-proto/src/h2/streams/rules.rs
translate() {
    printf '#[path = "%s"] mod rules;\n' "$1" > state.rs
    charon rustc --preset aeneas --sysroot default --start-from crate::rules::finish \
        -- --crate-type lib --edition=2021 -A dead_code state.rs
    aeneas -no-progress-bar -backend coq state.llbc
    # The library and its inner module share a name. Qualify the notation import.
    python3 "$root/scripts/mutate.py" State.v State.v $'\nImport Primitives.' $'\nImport Primitives.Primitives.'
    coqc State.v
}
cp "$root/scripts/checkers/Finish.v" .
cp "$bin/backends/coq/Primitives.v" .
coqc Primitives.v
translate "$source_file"
coqc Finish.v | tee assumptions
grep -F 'Closed under the global context' assumptions
python3 "$root/scripts/mutate.py" "$source_file" bad.rs 'was.remote || remote' 'was.remote && remote'
translate bad.rs
if coqc Finish.v >failure 2>&1 || ! grep -F 'Unable to unify' failure; then
    cat failure >&2
    exit 1
fi
echo 'Aeneas: rejected lost remote END_STREAM'
