#!/usr/bin/env bash
# A wrong gate transition must fail its own production contract.
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
work=$(mktemp -d .tools/lookout.XXXXXXXX)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/proofs" "$work/src/runtime"
cp crates/ritsu-core-proto/proofs/lookout_park.rs "$work/proofs/"
reject() {
    python3 scripts/mutate.py crates/ritsu-core-proto/src/runtime/arming.rs "$work/src/runtime/arming.rs" "$2" "$3"
    if "$verus" "$work/proofs/lookout_park.rs" --verify-only-module arming --verify-function "*$1" >"$work/log" 2>&1 ||
       ! grep -Fq 'verification results::' "$work/log" ||
       ! grep -Fq 'postcondition not satisfied' "$work/log" || ! grep -Fq "$4" "$work/log"; then
        cat "$work/log" >&2
        exit 1
    fi
    echo "Rejected $1: $5 (postcondition not satisfied: $4)"
}
reject new 'quiet: false,' 'quiet: true,' '!out.quiet' 'initial quiet credit'
reject enter 'self.sleepers += 1;' 'self.sleepers += 0;' 'old(self).sleepers + 1' 'missing sleeper'
reject leave 'let signal = self.resting;' 'let signal = false;' 'signal == old(self).resting' 'arming skipped'
reject leave 'self.quiet = false;' 'self.quiet = true;' '!final(self).quiet' 'wake forgotten between looks'
reject look 'all && self.quiet;' 'all;' 'out is Rest' 'rest too early'
reject look $'if self.sleepers != 0 {\n            return Action::Wait;' $'if self.sleepers != 0 {\n            return Action::Collect;' 'out is Collect' 'collect with a sleeper'
reject look $'if before[i] != now[i] {\n                return Action::Wait;' $'if before[i] != now[i] {\n                return Action::Collect;' 'out is Collect' 'ignore progress'
reject stop 'self.stopped = true;' 'self.stopped = false;' 'final(self).stopped' 'poll after retirement'
reject micros '            self.held_us' '            100' 'us ==' 'shorten the observation gap to 100 us'
reject micros 'if self.left > 0 && self.saved > 0 {' 'if self.left > 0 {' 'us ==' 'advance a held look without credit'
reject sampled 'self.saved.saturating_sub(1)' 'self.saved.saturating_sub(0)' 'final(self).saved ==' 'reuse the same credit'
reject sampled '&& !self.confirming;' ';' 'final(self).confirming ==' 'chain confirmations outside a hold'
reject sampled 'self.left = if found {' 'self.left = if found || retry {' 'final(self).left ==' 'refill the hold on a changed turn'
reject sampled 'self.left = if found {' 'self.left = if true {' 'final(self).left ==' 'renew the hold on every look'
reject sampled 'retry && self.left == 0' 'retry && self.left <= 1' 'final(self).confirming ==' 'buy a fast confirmation at demotion'
reject after_rest 'self.left.saturating_sub(elapsed)' 'self.left.saturating_sub(0)' 'final(self).left ==' 'carry expired hold through rest'
reject after_rest 'self.left.saturating_sub(elapsed)' 'self.left.saturating_add(elapsed)' 'final(self).left ==' 'grow the remainder during rest'
reject waiting_work 'else if before == now {' 'else if before != now {' 'result is Help' 'offer without an unchanged turn'
