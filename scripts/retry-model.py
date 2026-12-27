"""Is the retry that crates/ritsu/src/channel/fair.rs forwards ever needed?

Visits every state of a small model of both waiting lines of a bounded channel,
with and without `turn.forward`. A state is lost if nobody is awake and somebody
sleeps who could finish. The control drops the retry of a cancelled operation
instead, which has to be found.

The second part is not limited to states that can be reached. It takes every state in which
an invariant holds and checks that each step keeps it, without the forwarding. The
invariant says who is awake, and rules out a lost state. See docs/checking.md.
"""
from collections import deque
from itertools import product

WAITERS = 4


def explore(capacity, forward=True, cancel=True):
    """Return the number of states and a shortest path to a lost one."""

    # A waiter is (asleep, overdue). The position in the tuple is its ticket.
    def select(line):
        for i, (asleep, overdue) in enumerate(line):
            if asleep:
                return line[:i] + ((False, overdue),) + line[i + 1:]
        return line

    def push(used, readers, writers, waited):
        used += 1
        if waited and used < capacity:
            writers = select(writers)
        return used, select(readers), writers

    def pop(used, readers, writers):
        return used - 1, readers, select(writers) if used == capacity else writers

    def replace(state, side, line):
        return (state[0], line, state[2]) if side == 0 else (state[0], state[1], line)

    def poll(state, side, i):
        line, units = state[1 + side], (state[0], capacity - state[0])[side]
        rest = line[:i] + line[i + 1:]
        if units > sum(overdue for _, overdue in line[:i]):
            state = replace(state, side, rest)
            return push(*state, True) if side else pop(*state)
        line = line[:i] + ((True, True),) + line[i + 1:]
        if forward and units and any(asleep for asleep, _ in line[:i]):
            line = select(line)
        return replace(state, side, line)

    def drop(state, side, i):
        line, units = state[1 + side], (state[0], capacity - state[0])[side]
        rest = line[:i] + line[i + 1:]
        if cancel and units and not line[i][0]:
            rest = select(rest)
        return replace(state, side, rest)

    def following(state):
        used, readers, writers = state
        reserved = [sum(overdue for _, overdue in line) for line in (readers, writers)]
        if used > reserved[0]:
            yield "receive", pop(*state)
        elif len(readers) < WAITERS:
            yield "receive waits", (used, readers + ((True, False),), writers)
        if capacity - used > reserved[1]:
            yield "send", push(*state, False)
            # It lost its place between two locks. See retry() in channel.rs.
            yield "send after a second look", push(*state, True)
        elif len(writers) < WAITERS:
            yield "send waits", (used, readers, writers + ((True, False),))
        if used:
            yield "receive all", (0, readers, select(writers) if used == capacity else writers)
        for side, name in enumerate(("receiver", "sender")):
            for i, (asleep, _) in enumerate(state[1 + side]):
                if not asleep:
                    yield f"poll {name} {i}", poll(state, side, i)
                yield f"drop {name} {i}", drop(state, side, i)

    def lost(state):
        used, readers, writers = state
        idle = all(asleep for asleep, _ in readers + writers)
        return idle and (readers and used or writers and used < capacity)

    start = (0, (), ())
    origin, queue = {start: None}, deque([start])
    while queue:
        state = queue.popleft()
        if lost(state):
            path = []
            while origin[state]:
                state, name = origin[state]
                path.append(name)
            return len(origin), path[::-1]
        for name, after in following(state):
            if after not in origin:
                origin[after] = (state, name)
                queue.append(after)
    return len(origin), None


def woken(line):
    return sum(not asleep for asleep, _ in line)


def ordered(line):
    """Whoever was never woken stands behind everybody who was."""
    never = [asleep and not overdue for asleep, overdue in line]
    return never == sorted(never)


def receivers_hold(line, units):
    """An overdue wait sleeps only if as many overdue ones as there are units precede it.

    And while somebody sleeps, at least one wait is awake for each unit.
    """
    overdue = [asleep for asleep, overdue in line if overdue]
    return ordered(line) and not any(overdue[:units]) and (woken(line) >= units or woken(line) == len(line))


def senders_hold(line, units):
    """While a unit is free, the first overdue wait is awake, and somebody is."""
    overdue = [asleep for asleep, overdue in line if overdue]
    return ordered(line) and (not units or not line or woken(line) > 0 and not any(overdue[:1]))


def line_steps(line, units, capacity, senders, cancel=True):
    """All steps of one line without the forwarding. Units are values or free places."""

    def select(line):
        for i, (asleep, overdue) in enumerate(line):
            if asleep:
                return line[:i] + ((False, overdue),) + line[i + 1:]
        return line

    if units < capacity:
        # Every send tells a receiver. Only a receive from a full queue tells a sender.
        yield "a unit appears", select(line) if not senders or not units else line, units + 1
    if senders and not units:
        for more in range(1, capacity + 1):
            yield "all units appear", select(line), more
    if not senders and units:
        yield "all units go", line, 0
    if units > sum(overdue for _, overdue in line):
        yield "a new call takes a unit", line, units - 1
        if senders:
            yield "it had looked twice", select(line) if units > 1 else line, units - 1
    else:
        yield "a new call waits", line + ((True, False),), units
    for i, (asleep, _) in enumerate(line):
        rest = line[:i] + line[i + 1:]
        if not asleep and units > sum(overdue for _, overdue in line[:i]):
            # A sender that waited tells the next one while places are left.
            yield f"wait {i} is served", select(rest) if senders and units > 1 else rest, units - 1
        elif not asleep:
            yield f"wait {i} loses", line[:i] + ((True, True),) + line[i + 1:], units
        yield f"wait {i} is dropped", select(rest) if cancel and units and not asleep else rest, units


def induction(holds, senders, waits, capacity, cancel=True):
    """Return the number of states and the first step that breaks the invariant."""
    states = 0
    for length in range(waits + 1):
        for line in product(product((True, False), repeat=2), repeat=length):
            for units in range(capacity + 1):
                if not holds(line, units):
                    continue
                states += 1
                assert not (units and line and woken(line) == 0), "the invariant allows a lost state"
                for name, after, left in line_steps(line, units, capacity, senders, cancel):
                    if not holds(after, left):
                        return states, (line, units, name)
    return states, None


if __name__ == "__main__":
    for capacity in range(1, 5):
        for forward in (True, False):
            states, path = explore(capacity, forward)
            print(f"capacity {capacity}, forward {forward}: {states} states, {path or 'no lost wake'}")
            assert path is None
    states, path = explore(1, cancel=False)
    print(f"control: {path}")
    assert path
    for name, holds, senders in (("receivers", receivers_hold, False), ("senders", senders_hold, True)):
        states, broken = induction(holds, senders, waits=7, capacity=6)
        print(f"invariant of the {name}: {states} states, {broken or 'every step keeps it'}")
        assert broken is None
        states, broken = induction(holds, senders, waits=3, capacity=2, cancel=False)
        print(f"control: {broken}")
        assert broken
