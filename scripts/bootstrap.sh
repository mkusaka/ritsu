#!/usr/bin/env bash
# Provision a disposable x86_64 Linux development or CI environment.
# On an arm64 Mac, provide only what scripts/check.sh proofs needs.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} == --deductive ]]; then
    exec bash scripts/checkers/install.sh "${2:?expected a prover name}"
fi
if [[ ${1:-} == --herd ]]; then
    exec bash scripts/checkers/install-herd.sh
fi
if [[ ${1:-} == --kani ]]; then
    case "$(uname -sm)" in
        'Linux x86_64')
            target=x86_64-unknown-linux-gnu
            digest=1e1085ea784c153027bc0160b37fc530efbebad31751158f2a8063684de23e35 ;;
        'Darwin arm64')
            target=aarch64-apple-darwin
            digest=88de8afd40f652852bf5062621d5f0d71a9f2bac3fc70e40a2372ac96ad3eaeb ;;
        *) echo 'Kani requires x86_64 Linux or an arm64 Mac' >&2; exit 1 ;;
    esac
    name=kani-0.69.0
    folder="$PWD/.tools/kani"
    archive="$folder/$name-$target.tgz"
    mkdir -p "$folder/bundle"
    checksum() { printf '%s  %s\n' "$digest" "$archive" | shasum -a 256 --check; }
    if ! checksum >/dev/null 2>&1; then
        curl --retry 3 -fsSL "https://github.com/model-checking/kani/releases/download/$name/$name-$target.tar.gz" -o "$archive"
    fi
    checksum
    tar -xzf "$archive" --strip-components=1 -C "$folder/bundle"
    compiler=$(<"$folder/bundle/rust-toolchain-version")
    export RUSTUP_HOME="$folder/rustup"
    rustup toolchain install "$compiler" --profile minimal --no-self-update
    ln -sfn "$(rustup run "$compiler" rustc --print sysroot)" "$folder/bundle/toolchain"
    ln -sfn kani-driver "$folder/bundle/bin/kani"
    "$folder/bundle/bin/kani" --version
    exit 0
fi
if [[ $(uname -s) == Darwin && ${1:-} == --nextest ]]; then
    archive=.tools/nextest-macos.tgz
    digest=0418664e66de28e13d9e2cf8c3e0db947b2f59c6d5133c593538aef4e23f4ca8
    bin="${CARGO_HOME:-$HOME/.cargo}/bin"
    mkdir -p .tools "$bin"
    if ! echo "$digest  $archive" | shasum -a 256 --check --status 2>/dev/null; then
        curl --retry 3 -fsSL https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.154/cargo-nextest-0.9.154-universal-apple-darwin.tar.gz -o "$archive"
        echo "$digest  $archive" | shasum -a 256 --check
    fi
    tar -xzf "$archive" -C "$bin" cargo-nextest
    exit 0
fi
if [[ $(uname -sm) == 'Darwin arm64' ]]; then
    name=verus-0.2026.12.27.fb52791-arm64-macos
    archive=.tools/$name.zip
    digest=9aa31006c93e010339b03eabcee58125ea1e92fdf31816a2d50788462eb720cd
    mkdir -p .tools
    if ! echo "$digest  $archive" | shasum -a 256 --check --status 2>/dev/null; then
        curl --retry 3 -fsSL "https://github.com/verus-lang/verus/releases/download/release%2F0.2026.12.27.fb52791/$name.zip" -o "$archive"
        echo "$digest  $archive" | shasum -a 256 --check
    fi
    unzip -qo "$archive" -d .tools
    # Verus runs on this compiler. rustup keeps toolchains outside .tools.
    rustup run 1.100.1 rustc --version >/dev/null 2>&1 ||
        rustup toolchain install 1.100.1 --profile minimal --no-self-update
    .tools/verus-arm64-macos/verus --version
    exit 0
fi
[[ $(uname -sm) == 'Linux x86_64' ]] || { echo 'Requires x86_64 Linux or an arm64 Mac' >&2; exit 1; }
mkdir -p .tools
fetch() {
    if ! echo "$2  $1" | sha256sum --check --status 2>/dev/null; then
        curl --retry 3 -fsSL "$3" -o "$1"
        echo "$2  $1" | sha256sum --check
    fi
}
rustup toolchain install stable --profile minimal --component clippy,rustfmt --no-self-update
fetch .tools/nextest.tgz 4168dffaa1d41dd9490c7027e4f59fe654d0a139cebcc96bf418d42c7c4b0e31 \
  https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.154/cargo-nextest-0.9.154-x86_64-unknown-linux-gnu.tar.gz
tar -xzf .tools/nextest.tgz -C "${CARGO_HOME:-$HOME/.cargo}/bin" cargo-nextest
# Suites without proofs start sooner without the verifier.
if [[ ${WITH_VERUS:-1} == 1 ]]; then
    rustup toolchain install 1.100.1 --profile minimal --no-self-update
    fetch .tools/verus.zip 5ba9497f2f90cf652b3aced4b5cb259cac6345b69f47c4c704c6a8702e78ac75 \
        https://github.com/verus-lang/verus/releases/download/release%2F0.2026.12.27.fb52791/verus-0.2026.12.27.fb52791-x86-linux.zip
    unzip -qo .tools/verus.zip -d .tools
fi
if [[ ${WITH_OHM:-1} == 1 ]]; then
    fetch .tools/pinned.sh 18d2034d115e9b8f319f1d61f14858deb98d39759c0a81effb40f16eec70fdfd \
      https://labs.astral.sh/ohm/releases/ohm-1.100.0-18/install.sh
    OHM_INSTALL_DIR="$PWD/.tools/ohm" sh .tools/pinned.sh
fi
