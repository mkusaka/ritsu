"""Replay lookout sample counts, not timings. See docs/lookout-hold.md."""
import math
import random

FAST, SLOW = 1_000, 10_000  # microseconds on the replay clock


def replay(hold, arrivals, end, traffic_period=0):
    """No real clocks. An arrival starts a new turn with one movable child."""
    arrivals = iter(arrivals)
    at, last_turn, turn, pending, quiet_left, looks = SLOW, 0, 0, None, 0, 0
    confirming = False
    arrival, waits = next(arrivals, None), []
    while at <= end:
        looks += 1
        # An arrival exactly at a sample takes the scheduler's later ordering.
        if arrival is not None and arrival < at and pending is None:
            pending, turn = arrival, turn + 1
            arrival = next(arrivals, None)
        observed_turn = turn + ((at - 1) // traffic_period if traffic_period else 0)
        if pending is not None and last_turn == observed_turn:
            waits.append(at - pending)
            pending, quiet_left, confirming = None, hold, False
        else:
            confirming = pending is not None and not quiet_left and not confirming
            quiet_left = max(quiet_left - 1, 0)
        last_turn = observed_turn
        at += FAST if confirming or quiet_left else SLOW
    return waits, looks


def main():
    # Prior mixed probe: 50 ms between blocking episodes. Replay just the first
    # after quiet here. Prior rescue probe: gaps 0..6 ms; add 1 ms phase slack.
    # 5k singles is the no-waiting-child shape (5,000 arrivals, not 5,000 finds).
    for hold in range(1, 10):
        isolated = [replay(hold, [50_000 + phase], 80_000)[0][0]
                    for phase in range(0, SLOW, 100)]
        series = [replay(hold, [1, 11_000 + gap], 40_000)[0][1]
                  for gap in range(0, 7_001, 100)]
        waiting, light = replay(hold, [], 1_000_000, traffic_period=200)
        assert not waiting
        print(f"hold={hold}: isolated max={max(isolated)} us, series max={max(series)} us, light={light} looks")
        assert max(isolated) == SLOW + FAST and light == 100
        # The first observation on the last held tick cannot buy a fast one.
        assert (max(series) <= 2 * FAST) == (hold == 9)


def trial():
    # This is a lasting-child replay. Starts are a 4 ms stall plus the gap
    # apart; the count beyond 4 ms is diagnostic, not a finite-child replay.
    rng = random.Random(1)
    for hold in (8, 16, 100):
        rare, looks = replay(hold, range(1, 10_000_000, 1_000_000), 10_000_000)
        assert len(rare) == 10 and looks == 1000 + 9 * (hold + 1)
        assert replay(hold, [], 10_000_000)[1] == 1000
        print(f"hold={hold}: 100 looks/s without finds; {looks / 10:g} with one find/s")
        rng.seed(1)
        for label, gaps in (("9..30", (9 + i % 22 for i in range(500))),
                            ("9..100", (rng.randint(9, 100) for _ in range(500)))):
            starts = [1]
            for gap in gaps:
                starts.append(starts[-1] + (gap + 4) * FAST)
            waits, looks = replay(hold, starts, starts[-1] + SLOW + FAST)
            assert len(waits) == len(starts)
            ordered = sorted(waits[1:])
            p99 = ordered[math.ceil(len(ordered) * .99) - 1]
            late = sum(wait >= 4 * FAST for wait in ordered)
            print(f"hold={hold}, gaps {label} ms: p99 {p99} us, {late}/500 at or beyond 4 ms")
            if label == "9..30":
                assert (p99 <= 3 * FAST) == (hold == 100)


if __name__ == "__main__":
    main()
    trial()
