"""Same-model restart confirmation; `python3 ...` replays synthetic controls only."""
from collections import Counter
from math import sqrt
import random
from statistics import median

WINDOW_MS = 2000
RESTART_ROUNDS = 160  # Per arm per host; every baseline socket sample starts new processes.
MIN_ROUNDS = 144
MIN_HOSTS = 3
LIMIT = 1.10


def assess(hosts):
    """Each complete host supplies equal restart counts in P, P', C, C' order."""
    ratios, shares, disagree = [], [], False
    for p, pp, c, cc in hosts:
        med = [median(arm) for arm in (p, pp, c, cc)]
        # Fix the quiet reference from the lower half of the present controls only.
        present = sorted(p + pp)
        slow = 2 * median(present[:len(present) // 2])
        counts = tuple(sum(v > slow for v in arm) for arm in (p, pp, c, cc))
        a, b = (n / len(p) for n in counts[:2])
        # The controls may differ by sampling noise. Never use this allowance to pass a higher candidate share.
        pooled = (a + b) / 2
        disagree |= max(med[:2]) > LIMIT * min(med[:2]) or abs(a - b) > 3 * sqrt(2 * pooled * (1 - pooled) / len(p))
        ratios.append(median(c + cc) / median(p + pp))
        shares.append(counts)
    a, b, x, y = map(sum, zip(*shares))
    higher = x + y > 2 * max(a, b)
    ratio = median(ratios)
    status = 'unresolved' if disagree else 'miss' if higher or ratio > LIMIT else 'pass'
    total = sum(len(host[0]) for host in hosts)
    return status, ratio, tuple(n / total for n in (a, b, x, y))


def power(n=RESTART_ROUNDS, screens=600, baseline=.10):
    """Independent restarts, 3x quiet for slow starts, 5% quiet jitter; not a fleet estimate."""
    rng = random.Random(31)
    counts = Counter()
    for _ in range(screens):
        # Use the same states/noise across the three scenarios; plant only the trial labels.
        hosts = [[[(rng.random(), rng.uniform(.95, 1.05)) for _ in range(n)] for _ in range(4)] for _ in range(MIN_HOSTS)]
        for name, loss, share in [('equal', 1, baseline), ('median', 1.15, baseline), ('slow share', 1, 2 * baseline)]:
            samples = [[[(loss if i >= 2 else 1) * jitter * (3 if u < (share if i >= 2 else baseline) else 1)
                         for u, jitter in arm] for i, arm in enumerate(host)] for host in hosts]
            status, ratio, (p, pp, c, cc) = assess(samples)
            detected = ratio > LIMIT if name == 'median' else (c + cc) / 2 > max(p, pp)
            counts[name, status] += 1
            counts[name, 'detected'] += status == 'miss' and detected
    return counts


if __name__ == '__main__':
    for n in (40, 80, MIN_ROUNDS):
        for rate in (.02, .10):
            print(n, rate, dict(sorted(power(n, baseline=rate).items())))
