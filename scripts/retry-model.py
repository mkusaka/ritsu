"""Is the retry that crates/ritsu/src/channel/fair.rs forwards ever needed?

Visits every state of a small model of both waiting lines of a bounded channel,
with and without `turn.forward`. A state is lost if nobody is awake and somebody
sleeps who could finish. The control drops the retry of a cancelled operation
instead, which has to be found. See docs/checking.md.
"""
from collections import deque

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


if __name__ == "__main__":
    for capacity in range(1, 5):
        for forward in (True, False):
            states, path = explore(capacity, forward)
            print(f"capacity {capacity}, forward {forward}: {states} states, {path or 'no lost wake'}")
            assert path is None
    states, path = explore(1, cancel=False)
    print(f"control: {path}")
    assert path
