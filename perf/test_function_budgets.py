"""Policy controls; --native uses the same Linux collectors as Checks."""
from collections import Counter
import contextlib
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest

import costgate as gate

B = gate.budgets
N = gate.N


def rule(name='primary', unit='heap_calls', limit=0, *, instances='exact', expected=None):
    return dict(zip(B.FIELDS, ('wake', 'ritsu', name, instances, unit, B.SCOPES[unit], str(limit), 'deny',
                              expected or name, 'The selected path needs no extra work.', '{}'), strict=True))


class BudgetTests(unittest.TestCase):
    def test_masked_move_and_unresolved_heap(self):
        names = {1: 'primary', 2: 'sibling', 3: 'caller', 4: '__rustc::__rust_alloc', 5: 'other'}
        totals = dict(allocations=1, reallocations=0, syscalls=0)
        own = Counter({1: 4, 2: 4, 3: 8, 4: 1})
        base_arcs = Counter({(3, 31, 1): 2, (3, 32, 2): 5, (2, 21, 4): 1, (1, 11, 4): 12})
        head_arcs = Counter({(3, 31, 1): 5, (3, 32, 2): 2, (1, 11, 4): 1, (2, 21, 4): 12})
        base, head = [B.window(totals, own, Counter(), (hits, arcs), names.__getitem__)
                      for hits, arcs in (({(3, 31): 1, (3, 32): 1, (2, 21): 1}, base_arcs),
                                         ({(3, 31): 1, (3, 32): 1, (1, 11): 1}, head_arcs))]
        row = rule() | {'caller_ir': '{"x86_64":{"caller":2}}'}
        self.assertEqual(B.measure(row, [base], 1)[0][0], 'pass')
        self.assertEqual(B.measure(row, [head], 1)[0][0], 'over')
        with contextlib.redirect_stdout(io.StringIO()) as output:
            self.assertTrue(B.check([row], {'wake/ritsu': [totals, {'function_windows': [head]}]}, 1, gate.RUST, arch='x86_64'))
        self.assertIn('caller arc Ir grew: caller (3)', output.getvalue())
        self.assertIn('scripts/ir-debug.py --costgate', output.getvalue())
        mixed = B.window(totals, own, Counter(), ({(1, 11): 1}, head_arcs | {(1, 11, 5): 1}), names.__getitem__)
        self.assertEqual(B.measure(row, [mixed], 1)[0][0], 'inconclusive')

    def test_generic_roster_reused_window_and_syscall_total(self):
        row = rule('f::<.*>', 'instructions', 2, instances='each', expected='f::<u8>\tf::<u16>')
        base = dict(symbols=[['f::<u8>', 1, 0, 0, {}], ['f::<u16>', 2, 0, 0, {}]], syscalls=3)
        head = base | {'symbols': [['f::<u8>', 3, 0, 0, {}], ['f::<u16>', 3, 0, 0, {}]], 'syscalls': 4}
        self.assertEqual([r[0] for r in B.measure(row, [base, head], 1)], ['pass', 'pass'])
        self.assertEqual(B.measure(row | {'instances': 'sum'}, [base, head], 1)[0][0], 'over')
        self.assertEqual(B.measure(row, [head | {'symbols': head['symbols'][:1]}], 1)[0][0], 'not found')
        self.assertEqual(B.measure(row, [head, base], 1)[0][0], 'inconclusive')
        [syscalls] = B.measure(rule('f::<u8>', 'syscalls', 1), [base, head], 1)
        self.assertEqual((syscalls[0], syscalls[2]), ('pass', 1))

    def test_policy_csv_refuses_inclusive_and_false_clean_holdout(self):
        row = rule()
        for record, valid in ((row, True), (row | {'scope': 'inclusive'}, False), (row | {'reason': ' '}, False)):
            file = io.StringIO()
            B.write(file, [record])
            parsed = lambda: list(B.rows(file.getvalue().splitlines(), gate.OPERATIONS, gate.CORES))
            if valid:
                self.assertEqual(parsed(), [row])
            else:
                with self.assertRaises(ValueError):
                    parsed()
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertTrue(B.check([row | {'level': 'warn'}], {}, N, gate.RUST, strict=True))


def native():
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        (root / 'input').write_bytes(b't' * (N + 1))
        cases = []
        for version in ('base', 'moved'):
            binary = root / version / 'cost-work'
            binary.parent.mkdir()
            counted = binary.with_name('counted')
            config = ['--cfg', 'moved'] if version == 'moved' else []
            for exe, cfg in ((binary, []), (counted, ['--cfg', 'count_heap'])):
                gate.run('rustc', f'+{gate.RUST}', '--edition=2024', '--crate-name', 'cost_work', '-O',
                         '-Csymbol-mangling-version=v0', '-Crelocation-model=static', '-Clink-arg=-no-pie',
                         '-Cforce-unwind-tables=yes', *config, *cfg, '-o', exe, 'perf/function-budget-control.rs')
            code = gate.MAP['disassemble'](gate.text('objdump', '-dw', '--no-show-raw-insn', '--demangle=rust', binary).splitlines())
            cases.append(gate.capture(binary, counted, code, root, 'wake', 'ritsu', 'before', functions=True))
        base, moved = cases
        for vals, _ in cases:
            assert (vals['allocations'], vals['reallocations'], vals['bytes'], vals['syscalls']) == (N, 0, 8 * N, N), vals
        rename, inline = ['cost_work::old_name', 'cost_work::leaf']
        policies = [rule('cost_work::primary'), rule(rename, 'instructions', 1000), rule(inline, 'instructions', 1000)]
        for row, verdict in zip(policies, ('over', 'not found', 'not found'), strict=True):
            [before] = B.measure(row, base[1]['function_windows'], N)
            [after] = B.measure(row, moved[1]['function_windows'], N)
            assert before[0] == 'pass' and after[0] == verdict, (row, before, after, moved[1]['function_windows'])
        heap = B.measure(policies[0], base[1]['function_windows'], N)[0]
        assert B.measure(policies[0], moved[1]['function_windows'], N)[0][2] == N
        policies[0]['caller_ir'] = json.dumps({'x86_64': heap[3], 'aarch64': heap[3]})
        assert B.check(policies, {'wake/ritsu': moved}, N, gate.RUST, arch=gate.platform.machine())
        [reads] = B.measure(rule('cost_work::primary', 'syscalls', 1), moved[1]['function_windows'], N)
        assert (reads[0], reads[2]) == ('pass', N), reads
        row = rule('cost_work::generic::<.*>', 'instructions', 1000, instances='each',
                   expected='cost_work::generic::<u8>\tcost_work::generic::<u16>')
        values = B.measure(row, moved[1]['function_windows'], N)
        assert len(values) == 2 and all(r[0] == 'pass' for r in values), values
        total = B.measure(row | {'instances': 'sum'}, moved[1]['function_windows'], N)[0]
        assert total[2] == sum(r[2] for r in values), (total, values)
        print('native controls passed: masked allocations, rename, inline, each/sum and whole-window short reads', flush=True)


if __name__ == '__main__':
    if sys.argv[1:] == ['--native']:
        native()
    else:
        unittest.main()
