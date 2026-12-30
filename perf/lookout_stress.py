"""Adversarial lookout schedules. All times are virtual microseconds, never host timings."""
from itertools import accumulate
from random import Random
from statistics import median

from lookout_replay import FAST, SLOW, replay


def sample(rule, starts, end, lifetime=None):
    """Active, mixed workers; seed find at zero. A fresh turn per child.

    Overlapping starts are on separate owners. A child is seen on the first
    sample strictly after its start and confirmed on the next if still there.
    Its owner clears it at expiry, or a spare takes it immediately on help.
    """
    floor = 20 if rule == 'go20' else FAST
    hold = 8 if rule == 'grow' else rule
    last = quiet = looks = slow = i = 0
    tick = interval = at = floor
    pending = []
    waits = [None] * len(starts)
    while at <= end:
        looks += 1
        found = False
        for child in pending:
            delay = at - starts[child]
            if lifetime is None or delay < lifetime:
                waits[child] = delay
                found = True
        pending.clear()
        while i < len(starts) and starts[i] < at:
            if lifetime is None or at - starts[i] < lifetime:
                pending.append(i)
                slow += interval > FAST
            i += 1
        if found:
            if rule == 'grow':
                hold = min(128, 2 * hold) if at - last <= 50_000 else 8
            last, quiet = at, 0
        else:
            quiet += 1
        if rule in ('go20', 'go1'):
            tick = floor if quiet <= 50 else min(SLOW, 2 * tick)
        elif rule == 'always':
            tick = FAST
        else:
            tick = FAST if quiet < hold else SLOW
        interval = min(tick, FAST) if pending else tick
        at += interval
    return waits, looks, slow


def p99(delays):
    return sorted(delays)[len(delays) * 99 // 100]


def recurrence():
    end = 10_000_000
    rng = Random(360)
    latest = end - 11_000  # let even the last stall reach confirmation
    random_starts = [t for t in accumulate(rng.randint(1_000, 100_000) for _ in range(500))
                     if t <= latest]
    print('1. period_ms rule starts finds looks/s p99_us max_us over_2ms slow_first slower_than_8 finds_4ms')
    for ms in (9, 15, 30, 100, 'random'):
        starts = random_starts if ms == 'random' else range(ms * FAST, latest + 1, ms * FAST)
        baseline, _, _ = sample(8, starts, end)
        for rule in (8, 16, 32, 100, 'grow', 'go1', 'go20', 'always'):
            waits, looks, slow = sample(rule, starts, end)
            short, _, _ = sample(rule, starts, end, 4_000)
            assert None not in waits and max(waits) <= 11_000
            if rule == 'always':
                assert max(waits) <= 2_000 and all(a <= b for a, b in zip(waits, baseline))
            print(ms, rule, len(starts), len(waits), looks / 10, p99(waits), max(waits),
                  sum(w > 2_000 for w in waits), slow, sum(a > b for a, b in zip(waits, baseline)),
                  len(short) - short.count(None))
    # A later arrival can lose when an earlier find shifts the next slow tick.
    for rule in (16, 32, 100, 'grow', 'go1', 'go20'):
        for gap in range(8_000, 160_001, 1_000):
            starts = [10_000, 10_000 + gap]
            base, _, _ = sample(8, starts, 180_000)
            other, _, _ = sample(rule, starts, 180_000)
            if other[1] > base[1]:
                print('phase loss', rule, starts, 'waits', other, 'vs', base)
                break
        else:
            raise AssertionError(rule)
    # Cross-check against the original replay. Its seed at 1 is found at 11 ms.
    for gap in range(0, 20_001, 100):
        original, _ = replay(8, [1, 11_000 + gap], 50_000)
        assert sample(8, [gap], 39_000)[0] == original[1:]
    assert sample(8, [8_000], 20_000)[0] == [11_000]
    assert sample(8, [7_999], 20_000)[0] == [1_001]
    for gap in (9, 15, 30, 100):
        delay = sample(8, [gap * FAST], 120_000)[0][0]
        print('fixed gap after each find, ms', gap, 'hold 8 delay us', delay)
        assert sample(gap + 1, [gap * FAST], 120_000)[0] == [2_000]


def screen():
    # probe.rs: rearm at 1 ms, then slow looks at 11, 21, ...; 50 ms
    # between isolated probes. Each series child follows a confirmed find.
    for hold in (2, 8, 16):
        first, series, parked, extended = [], [], [], []
        for i in range(500):
            start = 12_000 + 100 * (i % 100) - FAST
            first.append(replay(hold, [start], 40_000)[0][0])
            gap = i % 7 * FAST
            wait = sample(hold, [gap], 20_000)[0][0]
            series.append(wait)
            # Two quiet looks clear the hold. Immediate child at rearm sees
            # a fast baseline and confirmation, regardless of the old hold.
            parked.append(2 * FAST if gap >= 2 * FAST else wait)
            extended.append(sample(hold, [(8 + i % 8) * FAST], 30_000)[0][0])
        scores = list(map(p99, (first, series, parked, extended)))
        print('5. hold', hold, 'first/series/all-park-series/8..15 gap p99 us', scores)
        assert scores[0] <= 12_000 and scores[2] <= 2_000
        assert (scores[1] <= 2_000) == (hold >= 8)
        assert (scores[3] <= 2_000) == (hold >= 16)
    hosts = [median([ratio] * 8) for ratio in (1.8, 1.9, 8.0)]
    assert median(hosts) <= 2 < max(hosts)
    print('5. synthetic series/control host ratios', hosts, 'median', median(hosts))
    assert p99([2_000] * 496 + [11_000] * 4) == 2_000
    assert p99([2_000] * 495 + [11_000] * 5) == 11_000
    print('5. 4 slow in 500 hidden at p99; 5 visible')
    for period in (1_000_000, 100_000):
        starts = range(period, 10_000_000, period)
        waits, looks, _ = sample(8, starts, 10_000_000)
        assert None not in waits and looks < 2_000
        print('5. light active: finds incl seed', 1 + len(waits), 'in 10 s, looks/s', looks / 10)
    assert replay(8, [], 1_000_000, traffic_period=200) == ([], 100)
    print('5. no pending work: 100 looks/s; pending at every changed turn:',
          1 + (1_000_000 - SLOW) // FAST, 'in first second, then 1000/s')


def burst():
    # One find at zero. Keep the eight-ms horizon and restore 1 ms
    # sampling after the burst. Count two observations within one ms.
    print('6. tick_us burst_ms looks_to_8ms early_hits/1000 hits/7001')
    for tick in (1_000, 500, 250, 20):
        for span in (1_000, 2_000, 8_000):
            ticks = list(range(tick, span + 1, tick)) + list(range(span + FAST, 8_001, FAST))
            # A pending child at the last tick forces one confirmation.
            ticks.append(9_000)
            i = 0
            hits = []
            for start in range(7_001):
                while ticks[i] <= start:
                    i += 1
                assert ticks[i + 1] - start <= 2 * FAST
                hits.append(ticks[i + 1] - start <= FAST)
            print(tick, span // FAST, len(ticks) - 1, sum(hits[:1000]), sum(hits))
            if span == 2_000 and tick == 500:
                assert len(ticks) - 1 == 10 and all(hits[:1000])
            if tick == FAST:
                assert not any(hits)
                break


if __name__ == '__main__':
    recurrence()
    screen()
    burst()
