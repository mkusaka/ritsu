#!/usr/bin/env bash
# Provision a disposable x86_64 Linux development or CI environment.
# On an arm64 Mac, provide only what scripts/check.sh proofs needs.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $(uname -sm) == 'Darwin arm64' ]]; then
    name=verus-0.2026.12.20.7c69201-arm64-macos
    archive=.tools/$name.zip
    digest=2b4d17369c8e8e19d20455cda8ac057685c0f0735483ea964f99f4c7ba56627c
    mkdir -p .tools
    if ! echo "$digest  $archive" | shasum -a 256 --check --status 2>/dev/null; then
        curl --retry 3 -fsSL "https://github.com/verus-lang/verus/releases/download/release%2F0.2026.12.20.7c69201/$name.zip" -o "$archive"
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
    fetch .tools/verus.zip eadaef1792343e7bb8c220d63411d228d898085f5a66bca79e15754cf443b365 \
        https://github.com/verus-lang/verus/releases/download/release%2F0.2026.12.20.7c69201/verus-0.2026.12.20.7c69201-x86-linux.zip
    unzip -qo .tools/verus.zip -d .tools
fi
if [[ ${WITH_OHM:-1} == 1 ]]; then
    fetch .tools/pinned.sh 18d2034d115e9b8f319f1d61f14858deb98d39759c0a81effb40f16eec70fdfd \
      https://labs.astral.sh/ohm/releases/ohm-1.100.0-18/install.sh
    OHM_INSTALL_DIR="$PWD/.tools/ohm" sh .tools/pinned.sh
fi
