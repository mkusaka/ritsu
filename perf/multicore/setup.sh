#!/usr/bin/env bash
# Prepare a fresh Ubuntu 24.04 machine for measure.py: compilers, tools and limits.
set -euo pipefail
cd "$(dirname "$0")/../.."
. /etc/os-release
[[ $ID == ubuntu && $VERSION_ID == 24.04 ]] || { echo "Expected Ubuntu 24.04, found $PRETTY_NAME" >&2; exit 1; }
rust=${BASELINE_RUST:-1.101.0} go=1.24.3
case $(uname -m) in
    x86_64) arch=amd64 digest=3333f6ea53afa971e9078895eaa4ac7204a8c6b5c68c10e6bc9a33e8e391bdd8 ;;
    aarch64) arch=arm64 digest=a463cb59382bd7ae7d8f4c68846e73c4d589f223c589ac76871b66811ded7836 ;;
    *) echo "No toolchain for $(uname -m)" >&2; exit 1 ;;
esac
# A fresh machine updates itself in the background, which costs CPU time.
sudo systemctl stop unattended-upgrades apt-daily.timer apt-daily-upgrade.timer 2>/dev/null || true
export DEBIAN_FRONTEND=noninteractive
sudo apt-get -o DPkg::Lock::Timeout=300 update -q
sudo apt-get -o DPkg::Lock::Timeout=300 install -qy build-essential curl ca-certificates bpftrace util-linux
if [[ ${REPLACEMENT_ATOMICS:-} == 1 ]]; then sudo apt-get install -qy gdb; fi
# perf belongs to a kernel, but one of another version mostly works. Some packages of cloud
# kernels lack the program. The set does not need it.
for package in "linux-tools-$(uname -r)" linux-tools-generic; do
    ! perf --version >/dev/null 2>&1 || break
    sudo apt-get install -qy "$package" || true
    perf=$(find -L /usr/lib/linux-*tools* -name perf -type f 2>/dev/null | sort -V | tail -n 1)
    [[ -z $perf ]] || sudo ln -sf "$perf" /usr/local/bin/perf
done
if ! "$HOME/.cargo/bin/cargo" "+$rust" --version >/dev/null 2>&1; then
    # From rustup-init.sha256 alongside each installer in the Rust archive.
    case $arch in
        amd64) sha=20a06e644b0d9bd2fbdbfd52d42540bdde820ea7df86e92e533c073da0cdd43c ;;
        arm64) sha=e3853c5a252fca15252d07cb23a1bdd9377a8c6f3efa01531109281ae47f841c ;;
    esac
    dir=$(mktemp -d)
    trap 'rm -rf "$dir"' EXIT
    url="https://static.rust-lang.org/rustup/archive/1.28.2/$(uname -m)-unknown-linux-gnu/rustup-init"
    curl --retry 3 --proto '=https' --tlsv1.2 -fsSL "$url" -o "$dir/rustup-init"
    echo "$sha  $dir/rustup-init" | sha256sum --check
    chmod +x "$dir/rustup-init"
    "$dir/rustup-init" -y --profile minimal --default-toolchain "$rust" --no-modify-path
fi
if [[ ! -x .tools/go/bin/go ]]; then
    mkdir -p .tools
    curl --retry 3 -fsSL "https://go.dev/dl/go$go.linux-$arch.tar.gz" -o /tmp/go.tar.gz
    echo "$digest  /tmp/go.tar.gz" | sha256sum --check
    tar -xzf /tmp/go.tar.gz -C .tools
fi
# 5,000 connections in each sample need ports and files.
sudo sysctl -qw net.ipv4.ip_local_port_range='10000 65535' net.ipv4.tcp_max_tw_buckets=2000 net.core.somaxconn=8192
for governor in /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor; do
    [[ ! -w $governor && ! -e $governor ]] || echo performance | sudo tee "$governor" >/dev/null || true
done
echo ready
