"""What did the retry add that an overtaken wait in a channel used to forward?

The forwarding is removed, see decision 0075. crates/ritsu/proofs/fair_channel.rs proves
that no wake is lost without it. This model asks what the proof does not state: what
happens if a woken wait is never polled. It visits every state of both waiting lines of a
bounded channel with up to four waits on each side, with and without the forwarding. The
control drops the retry of a cancelled operation, which has to be found.
"""
from collections import Counter, deque

WAITERS = 4


def explore(capacity, forward=True, cancel=True, wrong=None):
    """Return the states, a shortest path to a wrong one, and the forwarded wakes.

    A wrong state is a lost one if nothing else is given. The wakes are counted for each
    side, by whether the woken wait could have had a unit at that moment.
    """
    forwarded = Counter()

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
            woken = next(k for k, (asleep, _) in enumerate(line) if asleep)
            forwarded[side, woken in can_be_served(line, units)] += 1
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

    def lost(state, _):
        used, readers, writers = state
        idle = all(asleep for asleep, _ in readers + writers)
        return idle and (readers and used or writers and used < capacity)

    start = (0, (), ())
    origin, queue = {start: None}, deque([start])
    while queue:
        state = queue.popleft()
        if (wrong or lost)(state, capacity):
            path = []
            while origin[state]:
                state, name = origin[state]
                path.append(name)
            return len(origin), path[::-1], forwarded
        for name, after in following(state):
            if after not in origin:
                origin[after] = (state, name)
                queue.append(after)
    return len(origin), None, forwarded


def line_of(state, capacity, side):
    return state[1 + side], (state[0], capacity - state[0])[side]


def can_be_served(line, units):
    """The sleeping waits that would get a unit if they were polled now."""
    return [i for i, (asleep, _) in enumerate(line) if asleep and units > sum(overdue for _, overdue in line[:i])]


def held_back(side):
    """The woken waits are never polled, and they hold back more units than there are of them."""

    def wrong(state, capacity):
        line, units = line_of(state, capacity, side)
        woken = sum(not asleep for asleep, _ in line)
        return units > woken and can_be_served(line, units)

    return wrong


def oldest_sleeps(side):
    """The oldest wait sleeps while a unit is free."""

    def wrong(state, capacity):
        line, units = line_of(state, capacity, side)
        return units and line and line[0][0]

    return wrong


if __name__ == "__main__":
    for capacity in range(1, 5):
        for forward in (True, False):
            print(f"capacity {capacity}, forward {forward}")
            states, path, forwarded = explore(capacity, forward)
            print(f"  {states} states, {path or 'no lost wake'}")
            assert path is None
            for (side, useful), count in sorted(forwarded.items()):
                name = ("receiver", "sender")[side]
                print(f"  forwarded to a {name} that {'could' if useful else 'could not'} be served: {count}")
                assert side == 1 and capacity > 1 or not useful
            for side, name in enumerate(("receiver", "sender")):
                assert explore(capacity, forward, wrong=oldest_sleeps(side))[1] is None
                path = explore(capacity, forward, wrong=held_back(side))[1]
                print(f"  a stuck {name} holds back {'more than one unit' if path else 'one unit at most'}")
                assert bool(path) == (side == 1 and capacity > 1)
    path = explore(1, cancel=False)[1]
    print(f"control: {path}")
    assert path
