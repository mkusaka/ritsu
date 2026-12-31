#!/usr/bin/env bash
# Check production protocol decisions, not event delivery or I/O.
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
rules=$root/crates/ritsu-http-proto/src/h2/streams/rules.rs
ports=$root/crates/ritsu-ws/src/port_steps.rs
tls=$root/crates/ritsu-tls/src/stream/steps.rs
translate() {
    printf '#[path = "%s"] mod rules;\n#[path = "%s"] mod ports;\n#[path = "%s"] mod tls;\n' \
        "${1:-$rules}" "${2:-$ports}" "${3:-$tls}" > state.rs
    charon rustc --preset aeneas --sysroot default --start-from crate::rules::finish \
        --start-from crate::ports::has_residue --start-from crate::tls::handshake_exit \
        -- --crate-type lib --edition=2021 -A dead_code state.rs
    aeneas -no-progress-bar -backend coq state.llbc
    # The library and its inner module share a name. Qualify the notation import.
    python3 "$root/scripts/mutate.py" State.v State.v $'\nImport Primitives.' $'\nImport Primitives.Primitives.'
    coqc State.v
}
reject() {
    if coqc "$1.v" >failure 2>&1 || ! grep -F 'Unable to unify' failure; then
        cat failure >&2
        exit 1
    fi
    echo "Aeneas: rejected $2"
}
cp "$root/scripts/checkers/"{Finish,Transitions}.v .
cp "$bin/backends/coq/Primitives.v" .
coqc Primitives.v
translate
{ coqc Finish.v; coqc Transitions.v; } | tee assumptions
[[ $(grep -Fc 'Closed under the global context' assumptions) == 3 ]]
python3 "$root/scripts/mutate.py" "$rules" bad.rs 'was.remote || remote' 'was.remote && remote'
translate bad.rs
reject Finish 'lost remote END_STREAM'
python3 "$root/scripts/mutate.py" "$ports" bad.rs 'pending || !finished' 'pending && !finished'
translate '' bad.rs
reject Transitions 'missing queued WebSocket residue'
python3 "$root/scripts/mutate.py" "$tls" bad.rs 'finished && tickets && !failed' 'finished && tickets'
translate '' '' bad.rs
reject Transitions 'TLS tickets after handshake failure'
echo 'Aeneas: 3 production functions proved; 3 planted defects rejected'
