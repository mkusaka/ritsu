#!/usr/bin/env python3
"""How long one movable task can wait behind a turn that does not end, with the lookout on.

The other worker is the adversary. It picks the length of every turn and nap, and how late each
sample of the lookout is. The model has the clock rules of `Shared::work`, `Shared::patrol` and
`Shared::keep_watch`, not their text. It searches every reachable state, so the longest path is the
bound for these small numbers, and a cycle without help is a wait without an end.
One unit is half a millisecond. See docs/core-park-proof.md#one-task-behind-a-blocked-turn.
"""
import sys

WATCH, SLOW, LATE = 2, 20, 1
NEVER = float("inf")


def longest(every, turn_most, nap_most, rule="nap looks", lookout=True):
    """The longest wait. `every` stands for READ_CLOCK, or is 1 while a socket or timer is in use."""
    sys.setrecursionlimit(1_000_000)
    known, open_ = {}, set()

    def look(due, seen):
        """A look records the turn of the stuck worker and helps when it sees it again."""
        return (due, seen, False) if due else (WATCH, True, seen)

    def after(turn, due, seen, sample, based, length, nap):
        """States after this turn or nap, or the time of the help in it."""
        states = [(0, sample, based)]
        while states:
            at, sample, based = states.pop()
            if at + sample >= length or not lookout:
                left = max(0, due - length)
                if nap and rule == "nap looks":
                    left, now, helped = look(left, seen)
                    if helped:
                        yield length, None
                        continue
                    yield length, (turn, left, now, max(0, at + sample - length), based)
                else:
                    if nap and rule == "nap moves the deadline" and not left:
                        left = WATCH
                    yield length, (turn, left, seen, max(0, at + sample - length), based)
            elif nap and based:
                yield at + sample, None
            else:
                # The first sample records. With a sleeper the next one comes early.
                wait = WATCH if nap else SLOW
                states += [(at + sample, wait + late, True) for late in range(LATE + 1)]

    def wait(state):
        if state in known:
            return known[state]
        if state in open_:
            return NEVER
        open_.add(state)
        turn, due, seen, sample, based = state
        turn = (turn + 1) % every
        worst, helped = 0, False
        if turn == 0:
            due, seen, helped = look(due, seen)
        if not helped:
            choices = [(n, False) for n in range(1, turn_most + 1)] + [(n, True) for n in range(1, nap_most + 1)]
            for length, nap in choices:
                for spent, then in after(turn, due, seen, sample, based, length, nap):
                    worst = max(worst, spent + (wait(then) if then else 0))
                    if worst == NEVER:
                        break
        open_.discard(state)
        known[state] = worst
        return worst

    return max(wait((turn, due, False, sample, False))
               for turn in range(every) for due in range(WATCH + 1) for sample in range(SLOW + LATE + 1))


def main():
    print("| Turns to a clock read | Longest turn | Longest nap | Longest wait | Two looks |")
    print("| ---: | ---: | ---: | ---: | ---: |")
    for every, turn in [(1, 1), (1, 3), (4, 1), (4, 2), (8, 1)]:
        for nap in (1, 4, 45):
            found, bound = longest(every, turn, nap), 2 * (WATCH + every * turn + min(nap, 2 * (SLOW + LATE)))
            print(f"| {every} | {turn} | {nap} | {found} | {bound} |")
            assert found <= bound
    # The candidate before 2027-01-01, without and with a socket or a timer in use.
    assert longest(4, 1, 1, "nap moves the deadline") == NEVER
    assert longest(1, 1, 3, "nap moves the deadline") == NEVER
    print("Found: no end of the wait if a nap moves the deadline.")


if __name__ == "__main__":
    main()
