#!/usr/bin/env bash
# Matrix: [queues, meeting, futures, remaining, hostile]. Keep the job's
# RITSU_CHECK_FIRST and RITSU_CHECK_SCALE unchanged in each matrix member.
set -euo pipefail
part=${1:?missing seeds part}
check=(cargo +stable test --locked -p ritsu-check)
case "$part" in
  queues|meeting|futures|remaining) ;;
  hostile) exec cargo +stable test --locked -p ritsu-core-proto --test hostile_shuttle ;;
  *) exit 2 ;;
esac
args=()
for file in crates/ritsu-check/tests/*.rs; do
  name=${file##*/}
  name=${name%.rs}
  case "$name" in
    meeting) group=meeting ;;
    mailboxes|endpoints|channel) group=queues ;;
    cells|fanout|futures|handoff) group=futures ;;
    *) group=remaining ;;
  esac
  if [[ $group == "$part" ]]; then args+=(--test "$name"); fi
done
((${#args[@]}))
"${check[@]}" "${args[@]}"
if [[ $part == remaining ]]; then
  "${check[@]}" --lib
  "${check[@]}" --doc
fi
