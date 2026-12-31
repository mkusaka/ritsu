#!/usr/bin/env bash
# Opt-in only. No links, components or defaults in the user's rustup home.
set -euo pipefail
case "$1" in flux|prusti|aeneas|creusot) ;; *) echo 'Unknown prover' >&2; exit 2;; esac
mkdir -p ".tools/deductive/$1"
cd ".tools/deductive/$1"
export RUSTUP_HOME=$PWD/rustup
case $(uname -sm) in
    'Darwin arm64') mac=true ;;
    'Linux x86_64') mac=false ;;
    *) echo 'Requires x86_64 Linux or an arm64 Mac' >&2; exit 1 ;;
esac
fetch() {
    local file=${1##*/} sum=$2
    if ! echo "$sum  $file" | shasum -a 256 --check --status 2>/dev/null; then
        curl -fsSL --retry 3 "$1" -o "$file"
    fi
    echo "$sum  $file" | shasum -a 256 --check
    case $file in
        opam-*) cp "$file" opam; chmod +x opam ;;
        z3-*.zip) mkdir -p data/bin; unzip -qjo "$file" '*/bin/z3' -d data/bin ;;
        *.tar.xz) tar -xf "$file" ;;
        *.zip) unzip -qo "$file" ;;
        *.deb) dpkg-deb -x "$file" . ;;
        *) tar -xzf "$file" ;;
    esac
}
case "$1" in
    creusot)
        # Build the headless switch from the release's two Git pins. Keep the
        # compiler, prelude and Why3 configuration out of user directories.
        fetch https://codeload.github.com/creusot-rs/creusot/tar.gz/refs/tags/v0.16.0 \
            5b21f3c619ca5722700692d1a266768913f0e9a6089cd9224870079358fa2e4f
        export RUSTUP_TOOLCHAIN=nightly-2026-10-26
        rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --component rustc-dev,llvm-tools --no-self-update
        if [[ ${CREUSOT_RESTORE:-false} == true ]]; then
            exit 0
        fi
        opam_url=https://github.com/ocaml/opam/releases/download/2.5.2
        z3_url=https://github.com/Z3Prover/z3/releases/download/z3-5.3.2
        export OPAMROOT=$PWD/opamroot CAML_LD_LIBRARY_PATH=$PWD/switch/_opam/lib/stublibs
        if $mac; then
            fetch "$opam_url/opam-2.5.2-arm64-macos" 407e53416cfb49b41ce80e6d3c67a3df08df7f5028f407311f457f4e2a19004b
            fetch "$z3_url/z3-5.3.2-arm64-osx-13.3.zip" 524290057c943a044ec3d1372db65a9c93f333d9817d58191154c4719ff7f8ad
            fetch https://ftp.gnu.org/gnu/automake/automake-1.20.tar.xz f6f34dad4cbe395715762b0710f7c511e39bd5cf777e6b95818ccbecf7714248
            (cd automake-1.20 && ./configure --prefix="$OLDPWD/auto" && make install)
            export PATH="$PWD/auto/bin:$PATH"
            LIBRARY_PATH=$(pkg-config --variable=libdir gmp)
            export LIBRARY_PATH
            compiler=ocaml-system.5.5.2
        else
            fetch "$opam_url/opam-2.5.2-x86_64-linux" edfca2630c373b44b7ee1c2f81cd8dcf67468d0db57d6c02158de553ac63dbd4
            fetch "$z3_url/z3-5.3.2-x64-glibc-2.39.zip" 26d463cddad3901cbf86e3868c784914539f4e3f9b4de1a0b8dc2969806d60e2
            compiler=ocaml.5.5.2
        fi
        mkdir -p headless data/share/why3find
        cp creusot-0.16.0/creusot-deps.opam headless/
        ./opam init --bare -y --no-setup --disable-sandboxing
        ./opam var --global in-creusot-ci=true
        if [[ ! -d switch/_opam ]]; then
            ./opam switch create -y "$PWD/switch" "$compiler" --no-depexts --jobs=4
        fi
        ./opam install -y --switch="$PWD/switch" "$PWD/headless" --no-depexts --jobs=4
        cd creusot-0.16.0
        unset CARGO_TARGET_DIR
        cargo build --locked -p cargo-creusot -p creusot-rustc
        cargo run --locked --bin prelude-generator
        cp -R target/creusot/packages ../data/share/why3find/
        cp why3find.json creusot-install/creusot_why3.conf ../data/
        exit 0 ;;
    flux)
        base=https://github.com/flux-rs/flux/releases/download/nightly-2026-12-30
        if $mac; then
            fetch "$base/flux-aarch64-apple-darwin.tar.gz" ac88b12bce56eb8063301a8fbbc2d0280f0b8dabd98b6d309c9e5e7192249397
        else
            fetch "$base/flux-x86_64-unknown-linux-gnu.tar.gz" 770674457801e725706c9a0c4f3182225c922d4a2c3db81a1c90d14324231389
        fi
        date=2026-11-23 ;;
    prusti)
        base=https://github.com/prusti/prusti/releases/download/v-2026-11-27-1309
        if $mac; then
            fetch "$base/prusti-release-macos-arm64.zip" 32ddda614d5608215f94380a4c80b4cb0d04111fb922e418831f69d648b01286
        else
            fetch "$base/prusti-release-ubuntu-latest.zip" a76ae301b8184cfaf01e76f36cca858fc45bffa97f7eb22da84061242c104af4
        fi
        date=2026-08-15 ;;
    aeneas)
        base=https://github.com/AeneasVerif/aeneas/releases/download/nightly-2026.12.30-f06cd91
        if $mac; then
            coqc --version | grep 'version 9.3.0'
            fetch "$base/aeneas-macos-aarch64.tar.gz" b05ab38ebcde06bb83a0d3bc5e93c933052417a892f7d73e7d54641acd3699e1
        else
            fetch "$base/aeneas-linux-x86_64.tar.gz" 5039f442ff240f65292db8ffa988defba39cd82ebdbc8c4be488c82816339c08
            base=https://mirrors.edge.kernel.org/ubuntu/pool/universe/c/coq
            deb=8.18.0+dfsg-1build2_amd64.deb
            fetch "$base/coq_$deb" 22897a17a75d8930276f5eedd5cd29ac940f1ab4d4661b6a49ccc63577e54d3b
            fetch "$base/libcoq-core-ocaml_$deb" 027c8fb39db20de4910f8a75e0b9a32c0fbc27c6f532375ed7604757f71c12a9
            fetch "$base/libcoq-stdlib_$deb" af139bb3af8c71b5e991944a61eef5bba28038a715f71146fa046241bb614b23
        fi
        date=2026-11-25 ;;
esac
rustup toolchain install "nightly-$date" --profile minimal --no-self-update
