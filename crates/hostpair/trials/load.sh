#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
out=${1:?absolute output directory}
mkdir -p "$out" "$out/bin"
wrk=44a94c17d8e6a0bac8559b53da76848e430cb7a7
curl -fsSL --retry 3 "https://codeload.github.com/giltene/wrk2/tar.gz/$wrk" | tar -xz -C "$out"
make -j2 -C "$out/wrk2-$wrk" > "$out/wrk2-build.log" 2>&1
cp "$out/wrk2-$wrk/wrk" "$out/bin/wrk2"
curl -fsSL --retry 3 https://github.com/grafana/k6/releases/download/v2.4.0/k6-v2.4.0-linux-amd64.tar.gz | tar -xz -C "$out/bin" --strip-components=1 k6-v2.4.0-linux-amd64/k6
cargo +stable install --locked oha --version 1.17.0 --root "$out" > "$out/oha-build.log" 2>&1
export PATH="$out/bin:$PATH"
python3 -B load.py "$out" | tee "$out/summary.txt"
