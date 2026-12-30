"""Replay lookout sample counts, not timings. See docs/adaptive-lookout.md."""
FAST, SLOW = 1_000, 10_000  # microseconds on the replay clock


def replay(hold, arrivals, end, traffic_period=0):
    """No real clocks. An arrival starts a new turn with one movable child."""
    arrivals = iter(arrivals)
    at, last_turn, turn, pending, quiet_left, looks = SLOW, 0, 0, None, 0, 0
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
            pending, quiet_left = None, hold
        else:
            quiet_left = max(quiet_left - 1, 0)
        last_turn = observed_turn
        at += FAST if pending is not None or quiet_left else SLOW
    return waits, looks


def main():
    # Prior mixed probe: 50 ms between blocking episodes. Replay just the first
    # after quiet here. Prior rescue probe: gaps 0..6 ms; add 1 ms phase slack.
    # 5k singles is the no-waiting-child shape (5,000 arrivals, not 5,000 finds).
    for hold in range(1, 9):
        isolated = [replay(hold, [50_000 + phase], 80_000)[0][0]
                    for phase in range(0, SLOW, 100)]
        series = [replay(hold, [1, 11_000 + gap], 40_000)[0][1]
                  for gap in range(0, 7_001, 100)]
        waiting, light = replay(hold, [], 1_000_000, traffic_period=200)
        assert not waiting
        print(f"hold={hold}: isolated max={max(isolated)} us, series max={max(series)} us, light={light} looks")
        assert max(isolated) == SLOW + FAST and light == 100
        assert (max(series) <= 2 * FAST) == (hold == 8)


if __name__ == "__main__":
    main()
