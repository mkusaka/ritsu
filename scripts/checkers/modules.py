"""Write the per-source-module inventory, or check the committed snapshot."""
import argparse
from collections import Counter, defaultdict
import runpy

from contracts import FRAME, IO, PRUSTI, ROOT, RULES, WS, flux_groups
from kani_checks import CASES

CRATES = ('ritsu-http-proto', 'ritsu-ws', 'ritsu-tls', 'ritsu', 'ritsu-core-proto')
DOC = ROOT / 'docs/checker-modules.md'

# Candidates are small bodies, not promises about whole modules. A dash means
# no cheap additional claim identified in this pass, not an impossibility result.
NEXT = {
    'ritsu-http-proto': {
        'F: lengths and indices': 'headers packed plain framing field_line scan h2/frame_bytes h2/hpack/bounds h2/hpack/bits h3/varint h3/qpack/number h3/qpack/line',
        'P/C: admission and accounting': 'body declared outgoing h2/settings h2/hpack/decode h2/hpack/encode h2/hpack/huffman h2/streams/limits h2/streams/rules h3/frame h3/qpack/table',
        'A: transitions': 'selection h2/streams/machine h3/streams',
    },
    'ritsu-ws': {
        'F: lengths and indices': 'chunk frame/mask frame/rules utf8',
        'P/C: admission and accounting': 'frame outgoing',
        'A: transitions': 'port_steps shutdown waits',
    },
    'ritsu-tls': {
        'F: buffer bounds': 'stream/window',
        'P/C: results and loan accounting': 'stream/fault stream/send_slot stream/transfer_slot',
        'A: transitions': 'stream/steps stream/session_steps',
    },
    'ritsu': {
        'F: lengths and indices': 'batch_steps fs/cursor io/alignment_steps io/copy_steps io/cursor io/transfer_steps io/window_steps ring_steps ring_budget_steps core/readiness core/state',
        'P/C: credit and time arithmetic': 'io/deadline_steps io/interval io/interval_steps io/timer_steps primitives/credit_steps time/rate_steps core/timers/deadline',
        'A: transitions': 'exit_steps freeze_steps reaper_steps retry_steps submission_steps writer_steps core/duty',
    },
    'ritsu-core-proto': {
        'F: indices and packed words': 'metrics',
        'P/C: deadline and quota arithmetic': 'runtime/queue',
        'A: transitions': 'duty',
    },
}


def inventory():
    coverage = runpy.run_path(str(ROOT / 'scripts/proof-coverage.py'))['Coverage']()
    verus = coverage.proved()
    # The source walk treats the hyphenated `test-clock` feature as a test gate.
    production = set(coverage.production) | {IO / 'io/test_clock.rs'}
    aeneas = {RULES, WS / 'port_steps.rs', ROOT / 'crates/ritsu-tls/src/stream/steps.rs'}
    kani = {ROOT / path for cases in CASES.values() for _, path, *_ in cases}
    links = (('V', verus), ('K', kani),
             ('F', flux_groups()), ('P', PRUSTI), ('A', aeneas), ('C', {RULES, FRAME}))
    totals, details = [], []
    for crate in CRATES:
        base = ROOT / 'crates' / crate / 'src'
        paths = sorted(p.relative_to(base) for p in production if p.is_relative_to(base))
        pending = {f'{name}.rs': claim for claim, group in NEXT[crate].items() for name in group.split()}
        groups, counts = defaultdict(list), Counter()
        for path in paths:
            current = [key for key, members in links if base / path in members]
            counts.update(current)
            groups[', '.join(current) or '—', pending.pop(str(path), '—')].append(str(path))
        assert paths and not pending, (crate, pending)
        totals.append(f'| {crate} | {len(paths)} | ' + ' | '.join(str(counts[k]) for k, _ in links) + ' |')
        details += [f'## {crate}', '', '| Linked now | Cheap next claim | Source paths under `src/` |', '| --- | --- | --- |']
        for (current, claim), names in sorted(groups.items(), key=lambda row: row[1][0]):
            # Wrap identical rows so long lists remain readable in rendered Markdown.
            for i in range(0, len(names), 10):
                cells = ', '.join(f'`{name}`' for name in names[i:i+10])
                details.append(f'| {current} | {claim} | {cells} |')
        details.append('')
    return '\n'.join([
        '# Production module inventory', '',
        'One entry per production Rust source path (including feature-gated and',
        'shared emitters; inline modules are grouped under their source file).',
        'Test-only files are excluded. Model backends that the crate can build',
        'under `ritsu_model` are included, not counted as proofs.', '',
        'V = Verus source link from [proof coverage](proof-coverage.md); K = Kani',
        'harness that rejects a defect in the file; F = Flux; P = Prusti; A = Aeneas/Rocq; C = Creusot/Why3.',
        'A link means at least one body or shared expansion, not proof of every',
        'function in the file, contract strength, or proof of all its callers.',
        'A dash in the second column of the detailed tables means no cheap',
        'additional contract identified; async, synchronization and OS seams',
        'typically need adapters or a different checker. See the [trust list](checkers.md#caller-bounds-and-trust).', '',
        'Regenerate with `python3 scripts/checkers/modules.py --update`.', '',
        '| Crate | Paths | Verus | Kani | Flux | Prusti | Aeneas | Creusot |',
        '| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |',
        *totals, '', *details,
    ])


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--update', action='store_true')
    args = parser.parse_args()
    table = inventory()
    if args.update:
        DOC.write_text(table)
    elif DOC.read_text() != table:
        raise SystemExit(f'Stale {DOC.relative_to(ROOT)}: run python3 scripts/checkers/modules.py --update')
    else:
        print('\n'.join(line for line in table.splitlines() if line.startswith('| ritsu')))
        print(f'{DOC.relative_to(ROOT)} matches the five production source trees')
