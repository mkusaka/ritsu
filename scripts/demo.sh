#!/usr/bin/env bash
# Check every feature of the demo service, then verify every byte under load
# and across restarts, with one I/O driver.
#
#     scripts/demo.sh reactor|worker
#
# RITSU_DEMO_SECONDS, _CLIENTS and _RESTARTS set the size of the load.
set -euo pipefail
cd "$(dirname "$0")/.."
export RITSU_DEMO_DRIVER=${1:?usage: scripts/demo.sh reactor|worker}
export RITSU_DEMO_SECONDS=${RITSU_DEMO_SECONDS:-300} RITSU_DEMO_CLIENTS=${RITSU_DEMO_CLIENTS:-4} RITSU_DEMO_RESTARTS=${RITSU_DEMO_RESTARTS:-10}
out=${RITSU_CI_OUT:-.tools/ci-out}/demo-$1
rm -rf "$out"
mkdir -p "$out"
test=(cargo +stable test --release --locked -p ritsu-demo --features service)
"${test[@]}" --no-run
timeout 600 "${test[@]}" --lib --test service
ulimit -n 1024
# A failed run leaves the logs of the server here.
TMPDIR=$(cd "$out" && pwd) "${test[@]}" --test load -- --nocapture "with_the_$1_driver" 2>&1 | tee "$out/load.log"
grep -Fq '1 passed' "$out/load.log"
{ echo '```'; grep "^$1: " "$out/load.log"; echo '```'; } >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
