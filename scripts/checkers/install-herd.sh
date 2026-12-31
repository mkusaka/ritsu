#!/usr/bin/env bash
# Only the simulator, not the hardware test suite. Keep even opam's state local.
set -euo pipefail
mkdir -p .tools/weak
cd .tools/weak
fetch() {
    if ! echo "$2  $1" | shasum -a 256 --check --status 2>/dev/null; then
        curl --retry 3 -fsSL "$3" -o "$1"
        echo "$2  $1" | shasum -a 256 --check
    fi
}
case $(uname -sm) in
    'Darwin arm64') platform=arm64-macos; digest=407e53416cfb49b41ce80e6d3c67a3df08df7f5028f407311f457f4e2a19004b ;;
    'Linux x86_64') platform=x86_64-linux; digest=edfca2630c373b44b7ee1c2f81cd8dcf67468d0db57d6c02158de553ac63dbd4 ;;
    *) echo 'Expected an arm64 Mac or x86_64 Linux' >&2; exit 1 ;;
esac
fetch opam "$digest" "https://github.com/ocaml/opam/releases/download/2.5.2/opam-2.5.2-$platform"
chmod +x opam
fetch herd.tgz 1b72798457e678dec781ce914c4bd84dc6bae3c3c044cf4257d0974bf7f066ad \
    https://codeload.github.com/herd/herdtools7/tar.gz/refs/tags/7.58
tar xzf herd.tgz
export OPAMROOT=$PWD/root OPAMJOBS=3
[[ -f root/config ]] || ./opam init --bare -y --no-setup --disable-sandboxing
[[ -d root/weak ]] || ./opam switch create weak ocaml-system -y
export OPAMSWITCH=weak
./opam install -y --require-checksums dune.3.25.0 menhir.20260209 zarith.1.14
cd herdtools7-7.58
# Do not stamp the exported archive with the enclosing checkout's revision.
GIT_CEILING_DIRECTORIES="${PWD%/*}" make Version.ml PREFIX="$PWD"
LIBRARY_PATH="$(pkg-config --variable=libdir gmp)${LIBRARY_PATH:+:$LIBRARY_PATH}"
export LIBRARY_PATH
../opam exec -- dune build -j3 --profile release herd/herd.exe
_build/default/herd/herd.exe -version
