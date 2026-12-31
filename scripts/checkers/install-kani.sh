#!/usr/bin/env bash
# The release bundle and its compiler, apart from the user's rustup home.
set -euo pipefail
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
