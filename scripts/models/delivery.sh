#!/usr/bin/env bash
# Sample both message orders; reject the old scope observer decision by name.
set -euo pipefail
cd "$(dirname "$0")/../.."
root=$PWD/.tools/models
export DOTNET_ROLL_FORWARD=Major DOTNET_CLI_TELEMETRY_OPTOUT=1
export DOTNET_CLI_HOME=$root/dotnet NUGET_PACKAGES=$root/packages
# Generated C# needs no source links (the SDK assumes 40-digit Git IDs).
export EnableSourceLink=false EnableSourceControlManagerQueries=false
work=$(mktemp -d "$root/delivery.XXXXXX")
trap 'rm -rf "$work"' EXIT
cp scripts/models/Delivery.{p,pproj} "$work"
cd "$work"
p() { dotnet "$root/p/tools/net8.0/any/p.dll" "$@"; }
p compile
flags=(--schedules "${1:-20}" --seed 17 --max-steps 100 --fail-on-maxsteps)
p check --testcase CorrectOrder "${flags[@]}" | tee fixed.log
grep -F "Explored ${1:-20} schedules" fixed.log
status=0
p check --testcase LostBinding "${flags[@]}" > defect.log 2>&1 || status=$?
[[ $status == 1 ]] && grep -F 'Found 1 bug' defect.log &&
    grep -F 'refund stranded scope' PCheckerOutput/BugFinding/Delivery_*_*.txt || {
        tail -30 defect.log
        exit 1
    }
