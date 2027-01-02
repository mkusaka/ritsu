#!/usr/bin/env bash
# Disposable reference harness, not a dependency of the profiler or workspace.
set -euo pipefail
probe=${1:?expected absolute probe path}
out=${2:?expected absolute output path}
mkdir -p "$out/benches"
exec > >(tee "$out/receipt.txt") 2>&1
cd "$out"
version=0.20.2
case "$(uname -sm)" in
  'Linux x86_64') target=x86_64-unknown-linux-gnu ;;
  'Linux aarch64') target=aarch64-unknown-linux-gnu ;;
  *) echo 'Inconclusive: no Gungraun 0.20.2 runner for this host in the pinned release'; exit 2 ;;
esac
archive=gungraun-runner-v$version-$target.tar.gz
url=https://github.com/gungraun/gungraun/releases/download/v$version
curl -fLsS --retry 2 -O "$url/$archive" -O "$url/$archive.sha256"
sha256sum -c "$archive.sha256"
tar xf "$archive"
runner=$(find "$PWD" -type f -name gungraun-runner -print -quit)
test -x "$runner"
export GUNGRAUN_RUNNER=$runner PROF_PROBE=$probe
if [[ -n ${PROF_PERF:-} ]]; then
  export PATH="${PROF_PERF%/*}:$PATH"
fi
tee Cargo.toml >/dev/null <<TOML
[workspace]
[package]
name = "profile-reference"
version = "0.0.0"
edition = "2024"
publish = false
[dev-dependencies]
gungraun = "=$version"
[[bench]]
name = "probe"
harness = false
TOML
tee benches/probe.rs >/dev/null <<'RUST'
use gungraun::{BinaryBenchmarkConfig, Command, Perf, Tool, binary_benchmark, binary_benchmark_group, main};

#[binary_benchmark]
#[bench::base(0)]
#[bench::planted(10)]
fn probe(dose: u64) -> Command {
    Command::new(std::env::var_os("PROF_PROBE").unwrap())
        .arg("1000000")
        .env("PROF_DOSE", dose.to_string())
        .build()
}

binary_benchmark_group!(name = fixture, benchmarks = [probe]);
main!(config = BinaryBenchmarkConfig::default()
      .default_tool(Tool::Perf)
      .tool(Perf::with_args(["-e", "cpu-clock"]).record(true).record_args(["--call-graph", "dwarf"])),
      binary_benchmark_groups = fixture);
RUST
cargo +stable bench --bench probe
find target -name '*.data' -print
