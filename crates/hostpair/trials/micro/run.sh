#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")"
out=${1:?absolute output directory}
mkdir -p "$out"
failed=0
bench() {
    local name=$1 tool=$2 result=0
    shift 2
    { time cargo +stable bench --locked --bench "$tool" -- "$@"; } >"$out/$name.txt" 2>&1 || result=$?
    echo "exit $result" >>"$out/$name.txt"
    printf '%s %s\n' "$name" "$result"
    case "$tool:$result" in
        *:0|tango:1|gungraun:3) ;;
        *) failed=1 ;;
    esac
}
bench criterion-a criterion --save-baseline a --noplot
PLANT=1 bench criterion-b criterion --baseline a --noplot
bench tango tango compare --strip-baseline 'a/**' --strip-candidate 'b/**' --noise-threshold 2 --time 1
bench divan divan --min-time 0.25 --max-time 1
bench gungraun-a gungraun --save-baseline=a
for plant in equal loss3 loss15 fast slow; do
    PLANT=$plant bench "gungraun-$plant" gungraun --baseline=a
done
exit "$failed"
