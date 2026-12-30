"""Deterministic ready-burst model, not wall time. See docs/mixed-task-sizes.md."""
from collections import Counter, deque
from heapq import heappop, heappush
from random import Random


SMALL, MEDIUM, LARGE = 5, 200, 20_000  # microseconds
MIX = [SMALL] * 950 + [MEDIUM] * 49 + [LARGE]


def replay(work, previous, workers, arm, cost=0):
    """Return completion times in ns by task id, transfers and deferrals."""
    marked = [t >= 100 for t in previous]
    queues = [deque(range(i, len(work), workers)) for i in range(workers)]
    turns = [0] * workers
    seen = [[None] * workers for _ in queues]
    patrol = [1_000_000] * workers
    ready = [(0, i) for i in range(workers)]
    asleep = set()
    done = [0] * len(work)
    moved = passed = 0

    def transfer(src, dst, count=None):
        nonlocal moved
        if count is None:
            count = min(32, (len(src) + 1) // 2)
        dst.extend(src.popleft() for _ in range(count))
        moved += count

    while ready:
        now, i = heappop(ready)
        q = queues[i]
        turns[i] += 1
        # No registered sources: read the clock every 32 turns.
        if turns[i] % 32 == 0 and now >= patrol[i]:
            patrol[i] = now + 1_000_000
            for k in range(1, workers):
                j = (i + k) % workers
                if j in asleep:
                    continue
                other = queues[j]
                stuck = seen[i][j] == turns[j]
                seen[i][j] = turns[j]
                if stuck:
                    transfer(other, q)
                    continue
                if len(other) > 2 * len(q) + 16:
                    transfer(other, q, (len(other) - len(q)) // 2)
                break
        if not q:
            for k in range(1, workers):
                other = queues[(i + k) % workers]
                if other:
                    transfer(other, q)
                    break
            else:
                asleep.add(i)
                continue
        task = q.popleft()
        if q and marked[task]:
            if arm == 'pass' and not marked[q[0]]:
                marked[task] = False
                q.append(task)
                passed += 1
                task = q.popleft()
            elif arm == 'give' and workers > 1:
                j = min((j for j in range(workers) if j != i), key=lambda j: len(queues[j]))
                transfer(q, queues[j])
                if j in asleep:
                    asleep.remove(j)
                    heappush(ready, (now, j))
        assert not done[task]
        done[task] = now + work[task] * 1000 + cost
        heappush(ready, (done[task], i))
    assert all(done) and not any(queues) and passed <= sum(t >= 100 for t in previous)
    assert max(done) * workers >= sum(work) * 1000 + cost * len(work)
    return done, moved, passed


def p99(values):
    return sorted(values)[(99 * len(values) - 1) // 100] / 1000 if values else '-'


def cases(size, kind):
    rng = Random(17)
    for _ in range(20):
        work = MIX * (size // 1000)
        if kind in ('small', 'long'):
            work = [SMALL if kind == 'small' else MEDIUM] * size
        rng.shuffle(work)
        previous = work.copy()
        if kind == 'change':
            rng.shuffle(previous)
        elif kind == 'wrong':
            previous = [MEDIUM if t == SMALL else SMALL for t in work]
        elif kind == 'cold':
            previous = [0] * size
        assert Counter(work) == (Counter({work[0]: size}) if kind in ('small', 'long')
                                 else Counter(MIX * (size // 1000)))
        yield work, previous


def run(workers, size, kind, arm, cost):
    small, medium, large, drain = [], [], [], []
    moves = passes = 0
    classes = {SMALL: small, MEDIUM: medium, LARGE: large}
    for work, previous in cases(size, kind):
        done, moved, passed = replay(work, previous, workers, arm, cost)
        moves += moved
        passes += passed
        drain.append(max(done))
        for t, end in zip(work, done):
            classes[t].append(end)
        # Even omniscient workers cannot finish k small polls in fewer waves.
        ideal = ((work.count(SMALL) * 99 + 99) // 100 + workers - 1) // workers * SMALL
        assert not small or p99(small[-work.count(SMALL):]) >= ideal
    print(workers, size, kind, arm, cost, ideal or '-', *map(p99, (small, medium, large, drain)),
          moves, passes)


if __name__ == '__main__':
    assert replay([200, 5], [200, 5], 1, 'pass') == ([205000, 5000], 0, 1)
    assert replay([200, 5], [200, 5], 1, 'give') == ([200000, 205000], 0, 0)
    # An adversarial phase reversal: the old slow head is now the short reply.
    for arm in ('core', 'pass', 'give'):
        times, _, _ = replay([5, 20_000], [200, 5], 1, arm)
        assert times[0] == (20_005_000 if arm == 'pass' else 5_000)
        print('phase reversal', arm, 'first short finishes at', times[0] // 1000, 'us')
    print('workers size history arm tax_ns ideal5 p99_5 p99_200 p99_20k drain_us moves passes')
    for n, size in ((8, 1000), (12, 1000), (8, 8000), (1, 1000)):
        for kind in ('repeat', 'change', 'cold', 'wrong', 'small', 'long'):
            run(n, size, kind, 'core', 0)
            for arm in ('pass', 'give'):
                for cost in (0, 100):
                    run(n, size, kind, arm, cost)
