"""Finite counterfactual, not a Linux simulation or timing result.

A readable socket wakes the peer while a computing task has the only CPU.
The computing worker reaches repeated poll boundaries but misses the I/O
role. Compare waiting for the next switch with yielding at a safe boundary.
"""
from itertools import product


def service(ready, switch, polls, *, eligible, peer_runs):
    return next((end for end in polls if eligible and peer_runs and ready <= end < switch), switch)


def check():
    polls = range(100, 901, 100)
    maximum = [0, 0]
    for ready in range(1, 901):
        for eligible, peer_runs in product((False, True), repeat=2):
            control = service(ready, 900, polls, eligible=False, peer_runs=peer_runs)
            trial = service(ready, 900, polls, eligible=eligible, peer_runs=peer_runs)
            assert ready <= trial <= control
            if eligible and peer_runs:
                assert trial - ready < 100
                maximum[0] = max(maximum[0], control - ready)
                maximum[1] = max(maximum[1], trial - ready)
            else:
                assert trial == control
    # A stopped worker cannot be made runnable by sched_yield; the patrol must remain.
    print(f'3600 modeled cases: max delay {maximum[0]} -> {maximum[1]} model us when the peer runs; no gain otherwise')


if __name__ == '__main__':
    check()
