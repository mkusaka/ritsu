"""Closed load of echo requests on W workers with one event queue. Times in us.

    python3 perf/queue_model.py            compares the designs, see docs/task-core-queues.md

A model of the rules in runtime.rs, not of the hardware: a turn takes TURN (with some spread), a request
that was answered comes back after CLIENT. It asks where requests wait."""
import heapq, random, sys
from collections import deque

def run(W=8, conns=1000, turn=3.9, client=25.0, wait=0.6, steal_cost=0.3, seed=1, until=120_000, warm=30_000, **o):
    rnd = random.Random(seed)
    batch, haul = o.get("batch", 128), o.get("haul", 32)
    look_time, look_turns = o.get("look_time", 50.0), o.get("look_turns", 64)
    level_every, spread, home = o.get("level", 1000.0), o.get("spread"), o.get("home", False)
    level_look, long_queue = o.get("level_look", False), o.get("long", 0)
    fair = o.get("fair", False)
    Q = [deque() for _ in range(W)]
    ready = deque()                       # what the kernel has, in order of arrival
    at = [0.0] * conns                    # when the request of a connection arrived
    seen_at = [0.0] * conns               # when its event was taken from the kernel
    role = None                           # the worker that sleeps in the event queue
    asleep, searching = set(), set()
    looked, turns, patrol = [0.0] * W, [0] * W, [rnd.random() * level_every for _ in range(W)]
    H, n = [], 0
    def push(t, kind, x):
        nonlocal n; n += 1; heapq.heappush(H, (t, n, kind, x))
    lat, kernel, queued, lens, moves, looks, got = [], [], [], [], 0, 0, []
    for c in range(conns): push(rnd.random() * 500, "req", c)
    for w in range(W): push(0.0, "go", w)
    def take(w, t, most):
        nonlocal looks
        looks += 1; k = min(len(ready), most); got.append(k)
        for i in range(k):
            c = ready.popleft(); seen_at[c] = t
            if home: v = c % W
            elif spread == "round": v = (w + i) % W
            elif spread == "short": v = min(range(W), key=lambda x: (len(Q[x]), (x - w) % W))
            else: v = w
            Q[v].append(c)
            if v in asleep: wake(v, t)
    def wake(v, t):
        nonlocal role
        asleep.discard(v)
        if role == v: role = None
        push(t + 3.0, "go", v)
    while H:
        t, _, kind, x = heapq.heappop(H)
        if t > until: break
        if kind == "req":
            at[x] = t; ready.append(x)
            if role is not None:
                w, role = role, None
                asleep.discard(w); push(t + 1.5, "events", w)
            continue
        w = x
        if kind == "done":
            w, c = x
            if t > warm:
                lat.append(t - at[c])
            push(t + client * rnd.uniform(.5, 1.5), "req", c)
        cost = 0.0
        if kind == "events": take(w, t, batch); cost += wait; looked[w], turns[w] = t, 0
        elif role is None and ready and (turns[w] >= look_turns or t - looked[w] >= look_time):
            most = max(1, -(-len(ready) // W)) if fair else batch
            take(w, t, most); cost += wait; looked[w], turns[w] = t, 0
            if level_look:
                v = max(range(W), key=lambda y: len(Q[y]))
                if len(Q[v]) > 2 * len(Q[w]) + 16:
                    k = (len(Q[v]) - len(Q[w])) // 2
                    for _ in range(k): Q[w].append(Q[v].popleft())
                    moves += k; cost += steal_cost
        if t >= patrol[w]:
            patrol[w] = t + level_every; v = (w + 1) % W
            if len(Q[v]) > 2 * len(Q[w]) + 16:
                k = (len(Q[v]) - len(Q[w])) // 2
                for _ in range(k): Q[w].append(Q[v].popleft())
                moves += k; cost += steal_cost
        if not Q[w]:
            for d in range(1, W):
                v = (w + d) % W
                if len(Q[v]) > max(1, long_queue):
                    k = min((len(Q[v]) + 1) // 2, haul)
                    for _ in range(k): Q[w].append(Q[v].popleft())
                    moves += k; cost += steal_cost; break
        if not Q[w] and ready and role is None:
            most = max(1, -(-len(ready) // W)) if fair else batch
            take(w, t, most); cost += wait; looked[w], turns[w] = t, 0
        if Q[w]:
            c = Q[w].popleft(); turns[w] += 1
            searching.discard(w)
            if Q[w] and asleep and not searching:
                v = min(asleep); searching.add(v); wake(v, t)
            begin = t + cost
            if t > warm: kernel.append(seen_at[c] - at[c]); queued.append(begin - seen_at[c])
            push(begin + turn * rnd.uniform(.8, 1.2), "done", (w, c))
        else:
            asleep.add(w); searching.discard(w)
            if role is None: role = w
        if t > warm and rnd.random() < .02: lens.append(sorted(len(q) for q in Q))
    p = lambda v, f: sorted(v)[min(len(v) - 1, int(len(v) * f))] if v else 0
    span = (until - warm) / 1e6
    return dict(kreps=len(lat) / span / 1e3, p50=p(lat, .5), mean=sum(lat) / len(lat), p99=p(lat, .99), p999=p(lat, .999),
                kernel99=p(kernel, .99), queue50=p(queued, .5), queue99=p(queued, .99),
                shortest=sum(l[0] for l in lens) / len(lens), longest=sum(l[-1] for l in lens) / len(lens),
                moves=moves / max(1, len(lat)) * (until - warm) / until, events=sum(got) / max(1, len(got)), looks=looks / len(lat) * (until - warm) / until)
KEYS = ["kreps", "p50", "mean", "p99", "p999", "kernel99", "queue50", "queue99", "shortest", "longest", "moves", "events", "looks"]
def show(name, **o):
    r = [run(seed=s, **o) for s in (1, 2, 3)]
    print(f"{name:34}" + "".join(f"{sum(x[k] for x in r) / 3:9.2f}" if k in ("moves", "looks", "events") else f"{sum(x[k] for x in r) / 3:9.0f}" for k in KEYS), flush=True)


def main():
    V=[("as it is",{}),("rule 4: look after 64 turns",dict(look_time=1e9)),
    ("a: batch spread in turn",dict(spread="round")),("a: batch to the shortest queues",dict(spread="short")),
    ("b: only events per worker (1/W)",dict(fair=True)),("b: batches of 16",dict(batch=16)),
    ("c: home worker, steal any",dict(home=True)),("c: home worker, steal above 16",dict(home=True,long=16)),
    ("even out at each look",dict(level_look=True)),("even out at each look + rule 4",dict(level_look=True,look_time=1e9)),
    ("even out each 100 us",dict(level=100.0)),("steal up to half, no limit",dict(haul=10**9))]
    for W in (8,12,2):
        print(f"\n{W} workers"+" "*25+"".join(f"{k:>9}" for k in KEYS))
        for n,o in V: show(n,W=W,**o)


if __name__ == "__main__":
    main()
