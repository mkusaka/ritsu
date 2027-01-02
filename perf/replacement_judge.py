"""Candidate-independent replacement measurement checks shared by protocol calibration."""
import csv
import json
import math
from math import log
from statistics import median, quantiles

PASS, MISS, OPEN = 'pass', 'miss', 'no verdict'
SCREEN_ROUNDS = 10
SLOWER, FEWER = ('<', 1.10, 0), ('>', .90, 0)  # Against the present core.


def combine(items):
    values = list(items)
    return MISS if MISS in values else PASS if values and all(v == PASS for v in values) else OPEN


def csv_rows(path):
    with path.open(newline='') as f:
        yield from csv.DictReader(f)


def json_file(path):
    return json.loads(path.read_text()) if path.is_file() else {}


def num(value):
    try:
        n = float(value)
        return n if math.isfinite(n) and n >= 0 else None
    except (TypeError, ValueError):
        return None


def has(row, *keys):
    return all(num(row.get(k)) is not None for k in keys)


def quiet(values):
    lo, middle, hi = quantiles(map(float, values), n=4, method='inclusive')
    return hi - lo <= .1 * middle


def screened(hosts, arms, metrics, valid, *, count, both=False, again=None, repeat=None):
    """The rule of the free runners. Their hosts differ up to twofold, and one of them proves nothing.

    Each control is judged by itself: the ratio of the medians of a host, then the median over the
    hosts. Picking the better control on each host would bias the reference against our arm. Of
    `count` hosts and SCREEN_ROUNDS rounds, 90% and 80% have to be valid, and only the arms of a
    comparison can void it. Without `both` the limit applies to the present core only, and the ratio
    to Tokio is reported. `again` is a repeat of our arm and `repeat` one of the present core."""
    def against(control):
        names = [n for n in (control, arms[2], again, repeat if control == arms[0] else None) if n]
        ratios, same = {}, {}
        for host, rounds in sorted(hosts.items()):
            matches = [row for row in rounds.values() if all(
                a in row and not row[a].get('duplicate') and valid(row[a]) and all(num(row[a].get(m)) for m in metrics)
                for a in names)]
            if 5 * len(matches) >= 4 * SCREEN_ROUNDS:
                middle = {a: {m: median(num(r[a][m]) for r in matches) for m in metrics} for a in names}
                ratios[host] = {m: middle[arms[2]][m] / middle[control][m] for m in metrics}
                same[host] = {(copy, m): middle[copy][m] / middle[arm][m] for copy, arm in ((again, arms[2]), (repeat, control))
                              if copy in names for m in metrics}
        def over(results, key):
            return median(r[key] for r in results.values())
        # A host that left no artifact counts as well.
        if 10 * len(ratios) < 9 * max(count, len(hosts)):
            return OPEN, ratios
        if again and any(abs(over(same, (again, m)) - 1) > .03 for m in metrics):
            return OPEN, ratios
        if repeat in names and any(abs(log(over(same, (repeat, m)))) > abs(log(limit)) for m, (_, limit, _) in metrics.items()):
            return OPEN, ratios  # The present core misses against itself.
        missed = any(over(ratios, m) > limit if direction == '<' else over(ratios, m) < limit
                     for m, (direction, limit, _) in metrics.items())
        return MISS if missed else PASS, ratios

    verdicts, summary = zip(*(against(control) for control in arms[:2]))
    ratios = {m: tuple(median(r[m] for r in one.values()) if one else math.nan for one in summary) for m in metrics}
    return combine(verdicts[:2 if both else 1]), ratios if any(summary) else {}, summary


def checked_protocol(row):
    return (row.get('valid') == '1' and row.get('errors') == '0' and not row.get('failure') and
            has(row, 'requests', 'client_cpu', 'lag99_ns') and num(row['requests']) > 0 and
            num(row['client_cpu']) <= .9 and num(row['lag99_ns']) <= 100000)


def protocol_metrics(cell):
    metrics = dict(cpu_ns_per_request=SLOWER, p99_ns=SLOWER, rps=FEWER, upload_Bps=FEWER, download_Bps=FEWER)
    if cell == 'fresh':
        metrics |= dict(accepted_per_s=FEWER, replied_connections_per_s=FEWER)
    return metrics


def paid_capacity_metrics(cell):
    return [metric for metric, rule in protocol_metrics(cell).items() if rule == FEWER]


def paid_capacity_vote(cell, rounds):
    """One paid host: vote only after all four arms share the valid control rounds."""
    from protocells import CONTROL_ARMS, on_target
    from protocol_controls import screen

    metrics = paid_capacity_metrics(cell)
    common = {rnd: block for rnd, block in rounds.items() if all(
        a in block and checked_protocol(block[a]) and on_target('capacity', cell, block[a])
        and all(num(block[a].get(m)) for m in metrics) for a in (*CONTROL_ARMS, 'candidate'))}
    equal, plants, _, _ = screen({1: common}, cell, 1, 'capacity')
    if equal != PASS or set(plants) != set(metrics) or any(v != MISS for v in plants.values()):
        return OPEN, len(common), {}
    ratios = {}
    for metric in metrics:
        middle = {a: median(float(block[a][metric]) for block in common.values()) for a in ('candidate', 'present', 'tokio')}
        for control in ('present', 'tokio'):
            ratios[f'{metric}/{control}'] = middle['candidate'] / middle[control]
    status = PASS if all(ratios[f'{m}/present'] >= .9 for m in metrics) else MISS
    return status, len(common), ratios


if __name__ == '__main__':
    import sys
    from multicore.qualification import main

    if sys.argv[1:2] != ['paid-plan']:
        raise SystemExit('usage: replacement_judge.py paid-plan [--jobs N] [--minutes N]')
    main(['plan', *sys.argv[2:]])
