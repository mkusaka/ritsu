"""The model of queue_model.py with more loads: home workers, load that is not always there, a blocked worker, rare long requests.

Counts what the model cannot price: locks of a queue of another worker (push, steal), wakes and sleeps, each for one reply.
`away`: share of the tasks that did not go to their home. `long`, `least`: busy share of the busiest and of the idlest worker.
It knows the rules, not the hardware: such a lock costs 0.05 us, moving a task between processors nothing.
"""
import heapq, random, statistics, sys
from collections import deque
from multiprocessing import Pool
LIMIT = 1000.0
def run(W=8, conns=1000, turn=3.9, client=25.0, seed=1, until=150_000, warm=30_000, load="closed", place="own", block=0, spikes=0, skew=False,
        factor=2.0, slack=16, long_turn=50.0, batch=128, haul=32, call=True, follow=False):
    R = random.Random(seed); rnd = R.random
    Q = [deque() for _ in range(W)]; ready = deque()
    at = [0.0] * (conns + block); seen = [0.0] * (conns + block); big = [False] * (conns + block)
    home = [0 if skew else c % W for c in range(conns)] + [0] * block
    role, asleep, searching, holder = None, set(), set(), 0
    begun = [0.0] * W; number = [0] * W; looked = [0.0] * W; turns = [0] * W
    patrol = [rnd() * LIMIT for _ in range(W)]; saw = [[-1] * W for _ in range(W)]
    H, n = [], 0
    lat, S = [], dict(push_locks=0, steal_locks=0, wakes=0, away=0, placed=0, replies=0, sleeps=0, looks=0)
    busy = [0.0] * W; lens = []
    def push(t, k, x):
        nonlocal n; n += 1; heapq.heappush(H, (t, n, k, x))
    def add(k, t, v=1):
        if t > warm: S[k] += v
    if load == "closed":
        for c in range(conns): push(rnd() * 500, "req", c)
    else:
        kind, rate = load; gap = 1e6 / rate; t = 0.0; c = 0
        while t < until:
            if kind == "single": push(t, "req", c % conns); c += 1; t += gap
            else:
                for i in range(max(1, int(1000 / gap))): push(t + i * 0.7, "req", c % conns); c += 1
                t += 1000.0
    for b in range(block): push(rnd() * 5000, "req", conns + b)
    for w in range(W): push(0.0, "go", w)
    push(LIMIT, "watch", None)
    def wake(v, t):
        nonlocal role
        asleep.discard(v); add("wakes", t)
        if role == v: role = None
        push(t + 3.0, "go", v)
    def target(w, c, t):
        h = home[c]
        if place in ("own", "surplus"): return w
        awake = [v for v in range(W) if (v not in asleep) and (v == w or t - begun[v] < long_turn)]
        short = min(awake or [w], key=lambda v: (len(Q[v]), (v - w) % W))
        if place == "short": return short
        if place == "home": return h
        # mixed: home, unless it sleeps, is in a long turn, or is much longer than the shortest
        if h != w and h in asleep: return w if len(Q[w]) <= factor * len(Q[short]) + slack else short
        if h != w and t - begun[h] >= long_turn: return short
        return h if len(Q[h]) <= factor * len(Q[short]) + slack else short
    def take(w, t):
        cost, touched = 0.6, set(); add("looks", t)
        for _ in range(min(len(ready), batch)):
            c = ready.popleft(); seen[c] = t; v = target(w, c, t); Q[v].append(c); add("placed", t)
            if v != home[c]: add("away", t)
            if v != w: touched.add(v)
        for v in touched:
            add("push_locks", t); cost += 0.05
            if v in asleep: wake(v, t)
        if place == "surplus":
            # Hand half of the difference to the shorter of two others, in one piece.
            others = [v for v in range(W) if v != w and v not in asleep and t - begun[v] < long_turn]
            if others:
                v = min(R.sample(others, min(2, len(others))), key=lambda v: len(Q[v])); k = (len(Q[w]) - len(Q[v])) // 2
                if k > slack:
                    Q[v].extend(reversed([Q[w].pop() for _ in range(k)])); add("push_locks", t); cost += 0.05
        looked[w], turns[w] = t, 0; return cost
    def steal(w, v, t, most):
        k = min((len(Q[v]) + 1) // 2, most)
        for _ in range(k): Q[w].append(Q[v].popleft())
        add("steal_locks", t); return 0.3
    while H:
        t, _, k, x = heapq.heappop(H)
        if t > until: break
        if k == "req":
            at[x] = t; big[x] = x < conns and spikes and rnd() * spikes < 1; ready.append(x)
            if role is not None:
                w, role = role, None; asleep.discard(w); push(t + 1.5, "events", w)
            continue
        if k == "watch":
            push(t + LIMIT, "watch", None)
            idle = sorted(asleep)
            if idle:
                w = idle[-1]
                for v in range(W):
                    if v not in asleep and Q[v] and saw[w][v] == number[v]:
                        steal(w, v, t, haul); wake(w, t); break
                else:
                    if role is None and ready: role = None; wake(w, t)
                for v in range(W): saw[w][v] = number[v]
            continue
        cost = 0.0
        if k == "done":
            w, c = x
            if c >= conns: push(t + 50_000, "req", c)
            else:
                if t > warm: lat.append((t - at[c], big[c])); S["replies"] += 1
                if load == "closed": push(t + client * R.uniform(.5, 1.5), "req", c)
        else: w = x
        if k == "events": cost += take(w, t)
        elif role is None and ready and (turns[w] >= 64 or t - looked[w] >= 50): cost += take(w, t)
        if t >= patrol[w]:
            patrol[w] = t + LIMIT
            for d in range(1, W):
                v = (w + d) % W
                if v in asleep: continue
                stuck = saw[w][v] == number[v]; saw[w][v] = number[v]
                if stuck and Q[v]: cost += steal(w, v, t, haul); continue
                if len(Q[v]) > 2 * len(Q[w]) + 16:
                    for _ in range((len(Q[v]) - len(Q[w])) // 2): Q[w].append(Q[v].popleft())
                    add("steal_locks", t); cost += 0.3
                break
        if not Q[w]:
            for d in range(1, W):
                v = (w + d) % W
                if len(Q[v]) > 1 or (Q[v] and v not in asleep): cost += steal(w, v, t, haul); break
        if not Q[w] and ready and role is None: cost += take(w, t)
        if Q[w]:
            c = Q[w].popleft(); turns[w] += 1; searching.discard(w)
            if call and Q[w] and asleep and not searching:
                v = min(asleep); searching.add(v); wake(v, t)
            begun[w] = t + cost; number[w] += 1
            if follow: home[c] = w
            d = 50_000.0 if c >= conns else R.uniform(1000, 5000) if big[c] else turn * R.uniform(.8, 1.2)
            if t > warm: busy[w] += min(d, until - t)
            push(t + cost + d, "done", (w, c))
        else:
            asleep.add(w); searching.discard(w); add("sleeps", t)
            if role is None: role = w
        if load == "closed" and t > warm and rnd() < .02: lens.append((min(map(len, Q)), max(map(len, Q))))
    v = sorted(a for a, b in lat if not b); p = lambda f: v[min(len(v) - 1, int(len(v) * f))]; r = max(1, S["replies"])
    return dict(kreps=r / (until - warm) * 1e3, p50=p(.5), p99=p(.99), p999=p(.999), push=S["push_locks"] / r, steal=S["steal_locks"] / r, wakes=S["wakes"] / r,
                sleeps=S["sleeps"] / r, away=S["away"] / max(1, S["placed"]), long=max(busy) / (until - warm), least=min(busy) / (until - warm))
K = ["kreps", "p50", "p99", "p999", "push", "steal", "wakes", "sleeps", "away", "long", "least"]
D = [("own (as it is)", dict(place="own")), ("a shortest", dict(place="short")), ("c home", dict(place="home")),
     ("mixed, 1.5x + 8", dict(place="mixed", factor=1.5, slack=8)), ("mixed, 2x + 16", dict(place="mixed")), ("mixed, 4x + 32", dict(place="mixed", factor=4, slack=32)),
     ("mixed, 1.5x + 8, moving home", dict(place="mixed", factor=1.5, slack=8, follow=True)),
     ("surplus to one of two, > 16", dict(place="surplus", slack=16)), ("surplus to one of two, > 4", dict(place="surplus", slack=4))]
L = [("busy, 8 workers", dict(W=8)), ("busy, 12 workers", dict(W=12)), ("busy, all homes on one of 8", dict(W=8, skew=True)), ("busy, one of 8 blocked", dict(W=8, block=1)),
     ("busy, one long in 2,000, 8", dict(W=8, spikes=2000)),
     ("20,000/s bursts, 2", dict(W=2, load=("burst", 20000), until=400_000)), ("20,000/s singles, 2", dict(W=2, load=("single", 20000), until=400_000)),
     ("5,000/s bursts, 2", dict(W=2, load=("burst", 5000), until=1_000_000)), ("5,000/s singles, 2", dict(W=2, load=("single", 5000), until=1_000_000)),
     ("20,000/s bursts, 8", dict(W=8, load=("burst", 20000), until=400_000)), ("20,000/s singles, 8", dict(W=8, load=("single", 20000), until=400_000)),
     ("20,000/s bursts, homes on one", dict(W=2, load=("burst", 20000), skew=True, until=400_000)),
     ("5,000/s bursts, 1 of 2 blocked", dict(W=2, load=("burst", 5000), conns=64, block=1, until=1_000_000)),
     ("20,000/s, 1 long in 200, 2", dict(W=2, load=("burst", 20000), conns=64, spikes=200, until=1_000_000)),
     ("20,000/s, 1 long in 2,000, 2", dict(W=2, load=("burst", 20000), conns=64, spikes=2000, until=1_000_000))]
def one(job):
    load, design, seed = job
    return run(seed=seed, **L[load][1], **D[design][1])
if __name__ == "__main__":
    # Medians of SEEDS runs: python3 perf/queue_model_loads.py [SEEDS [LOAD ...]], and the lowest and highest p99.9 behind them
    seeds = int(sys.argv[1]) if len(sys.argv) > 1 else 12
    pick = [int(a) for a in sys.argv[2:]] or range(len(L))
    with Pool(4) as pool:
        for i in pick:
            print(f"\n{i:2} {L[i][0]:30}" + "".join(f"{k:>8}" for k in K))
            r = pool.map(one, [(i, d, s) for d in range(len(D)) for s in range(1, seeds + 1)], chunksize=1)
            for d, (name, _) in enumerate(D):
                x = r[d * seeds:(d + 1) * seeds]
                mid = {k: statistics.median(y[k] for y in x) for k in K}
                last = sorted(y["p999"] for y in x)
                print(f"   {name:30}" + "".join(f"{mid[k]:8.0f}" if k in K[:4] else f"{mid[k]:8.3f}" for k in K) + f"   {last[0]:.0f} to {last[-1]:.0f}", flush=True)
