"""Policy controls; --native also replays fixed binaries under Callgrind and strace."""
from collections import Counter
import contextlib
import io
from pathlib import Path
import sys
import tempfile
import unittest

import costgate as gate

B = gate.budgets
N = gate.N


def rule(name='primary', unit='rmw', scope='self', limit=0, *, instances='exact', expected=None):
    return dict(zip(B.FIELDS, ('wake', 'ritsu', name, instances, unit, scope, str(limit), 'deny',
                              expected or name, 'The selected path needs no extra work.', '{}'), strict=True))


class BudgetTests(unittest.TestCase):
    def test_masked_move_keeps_total_and_names_the_growing_caller(self):
        counts = dict(allocations=1, reallocations=0, bytes=24, syscalls=0, instructions=8, rmw=1)
        nodes = [['primary', 2, 0, True], ['sibling', 4, 1, True], ['caller', 1, 0, True],
                 ['__rustc::__rust_alloc', 1, 0, True]]
        base = dict(nodes=nodes, counts=counts, edges=[[2, 0, 1, 2], [2, 1, 1, 5], [1, 3, 1, 1]], stacks=[])
        head = base | {'nodes': [['primary', 4, 1, True], ['sibling', 2, 0, True], *nodes[2:]],
                       'edges': [[2, 0, 1, 5], [2, 1, 1, 2], [0, 3, 1, 1]]}
        rows = [rule(unit=unit, scope='inclusive') for unit in ('heap_calls', 'bytes', 'rmw')]
        for row in rows:
            self.assertEqual(B.measure(row, [base], 1)[0][0], 'pass')
            self.assertEqual(B.measure(row, [head], 1)[0][0], 'over')
        case = lambda window: {'wake/ritsu': [counts, {'function_windows': [window]}]}
        with contextlib.redirect_stdout(io.StringIO()) as output:
            self.assertTrue(B.check(rows, case(head), 1, gate.RUST, baseline=case(base)))
        self.assertIn('function over [deny]', output.getvalue())
        self.assertIn('caller arc Ir grew: caller (3)', output.getvalue())
        self.assertIn('scripts/ir-debug.py --costgate', output.getvalue())

    def test_shared_callee_does_not_turn_unknown_into_zero(self):
        data = dict(counts=dict(rmw=8, allocations=1, reallocations=0, bytes=24, syscalls=1),
                    nodes=[['primary', 2, 0, True], ['sibling', 1, 0, True], ['work', 10, 8, True],
                           ['__rustc::__rust_alloc', 1, 0, True]],
                    edges=[[0, 2, 1, 9], [1, 2, 1, 2], [2, 3, 1, 1]], stacks=[[['', 'work', 'primary'], 1]])
        for unit, want in [('rmw', (0, 8)), ('heap_calls', (0, 1)), ('bytes', (0, 24)), ('syscalls', (1, 1))]:
            with self.subTest(unit):
                [result] = B.measure(rule(unit=unit, scope='inclusive'), [data], 1)
                self.assertEqual((result[0], result[2]), ('over' if unit == 'syscalls' else 'inconclusive', want))
        data['edges'].pop(1)  # One unexplained entrance still leaves the shared costs unknown.
        self.assertEqual(B.measure(rule(scope='inclusive'), [data], 1)[0][2], (0, 8))
        data['edges'][0][-1] = 11
        self.assertEqual(B.measure(rule(scope='inclusive'), [data], 1)[0][2], (8, 8))
        data['edges'].append([2, 0, 1, 2])
        self.assertEqual(B.measure(rule(scope='inclusive'), [data], 1)[0][0], 'inconclusive')

    def test_minus_window_and_generic_roster(self):
        row = rule('f::<.*>', 'instructions', limit=2, instances='each', expected='f::<u8>\tf::<u16>')
        base = dict(nodes=[['f::<u8>', 1, 0, True], ['f::<u16>', 2, 0, True]],
                    counts=dict(instructions=3, allocations=0, reallocations=0),
                    edges=[], stacks=[])
        head = base | {'nodes': [['f::<u8>', 3, 0, True], ['f::<u16>', 3, 0, True]]}
        self.assertEqual([r[0] for r in B.measure(row, [base, head], 1)], ['pass', 'pass'])
        self.assertEqual(B.measure(row | {'instances': 'sum'}, [base, head], 1)[0][0], 'over')
        self.assertEqual(B.measure(row, [base], 1)[0][0], 'pass')
        self.assertEqual(B.measure(row, [head | {'nodes': head['nodes'][:1]}], 1)[0][0], 'not found')
        self.assertEqual(B.measure(row, [base, base | {'nodes': []}], 1)[0][0], 'not found')
        self.assertEqual(B.measure(row, [head, base], 1)[0][0], 'inconclusive')

    def test_unwound_syscalls_are_uncertain_not_zero(self):
        records = ['1 write(1, "costgate:start\\n", 15) = 15',
                   '1 read(3, "t", 1) <unfinished ...>', '2 futex(...) = 1', ' > bad unwind',
                   '1 <... read resumed>) = 1', ' > caller', '1 write(1, "costgate:end\\n", 13) = 13']
        frames = Counter()
        calls = gate.syscall_window(records, lambda line: 'primary' if 'caller' in line else None, frames)
        self.assertEqual(calls, {'futex': 1, 'read': 1})
        self.assertEqual(frames, {('primary',): 1, (None,): 1})

    def test_strace_frames_decode_file_offsets_and_virtual_addresses(self):
        headers = [' 12 .text         00000080  0000000000400100  0000000000400100  00001100  2**4']
        code = {0x400120: ('primary', {0x400120: None, 0x400125: None})}
        decode = gate.frame_decoder(headers, code)
        for offset in ('1125', '400125'):
            self.assertEqual(decode(f' > /tmp/cost-work(_mangled+0x5) [0x{offset}]\n'), 'primary')
        self.assertIsNone(decode(' > /tmp/cost-work() [0x9999]'))
        self.assertEqual(decode(' > /usr/lib/libc.so.6(read+0x5) [0x1234]'), '')

    def test_policy_csv_checks_roster_and_reason(self):
        for row in (rule(), rule() | {'reason': ' '}):
            with self.subTest(row):
                file = io.StringIO()
                B.write(file, [row])
                parsed = lambda: list(B.rows(file.getvalue().splitlines(), gate.OPERATIONS, gate.CORES))
                if row['reason'].strip():
                    self.assertEqual(parsed(), [row])
                else:
                    with self.assertRaises(ValueError):
                        parsed()


def native():
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        (root / 'input').write_bytes(b't' * N)
        cases = []
        for version in ('base', 'moved'):
            binary = root / version / 'cost-work'
            binary.parent.mkdir()
            config = ['--cfg', 'moved'] if version == 'moved' else []
            gate.run('rustc', f'+{gate.RUST}', '--edition=2024', '--crate-name', 'cost_work', '-O',
                     '-Csymbol-mangling-version=v0', '-Crelocation-model=static', '-Clink-arg=-no-pie',
                     '-Cforce-unwind-tables=yes', *config, '-o', binary, 'perf/function-budget-control.rs')
            code = gate.MAP['disassemble'](gate.text('objdump', '-dw', '--no-show-raw-insn', '--demangle=rust', binary).splitlines())
            frames = gate.strace_frames(binary, code)
            cases.append(gate.capture(binary, binary, code, root, 'wake', 'ritsu', 'before', functions=True, frame=frames))
        (base, moved) = cases
        for unit in ('allocations', 'reallocations', 'bytes', 'syscalls', 'rmw'):
            assert base[0][unit] == moved[0][unit], (unit, base[0], moved[0])
        selectors = ['cost_work::primary', 'cost_work::old_name', 'cost_work::leaf']
        policies = [rule(selectors[0], unit, 'inclusive') for unit in ('heap_calls', 'bytes', 'syscalls')]
        policies += [rule(name, 'instructions', limit=1000) for name in selectors[1:]]
        expected = ['over', 'over', 'over' if frames else 'inconclusive', 'not found', 'not found']
        for row, verdict in zip(policies, expected, strict=True):
            before = B.measure(row, base[1]['function_windows'], N)
            after = B.measure(row, moved[1]['function_windows'], N)
            clean = 'inconclusive' if row['cost'] == 'syscalls' and not frames else 'pass'
            assert before[0][0] == clean and after[0][0] == verdict, (row, before, after)
        if frames:
            one = policies[2] | {'at_most': '1'}
            assert B.measure(one, moved[1]['function_windows'], N)[0][2] == (N, N)
        assert B.check(policies, {'wake/ritsu': moved}, N, gate.RUST, baseline={'wake/ritsu': base})
        row = rule('cost_work::generic::<.*>', 'instructions', limit=1000, instances='each',
                   expected='cost_work::generic::<u8>\tcost_work::generic::<u16>')
        values = B.measure(row, moved[1]['function_windows'], N)
        assert len(values) == 2 and all(r[0] == 'pass' for r in values), values
        total = B.measure(row | {'instances': 'sum'}, moved[1]['function_windows'], N)[0]
        assert total[2][0] == sum(r[2][0] for r in values), (total, values)
        print(f'native controls: masked heap/bytes, rename, inline and each/sum verified; syscall {expected[2]}', flush=True)


if __name__ == '__main__':
    if sys.argv[1:] == ['--native']:
        native()
    else:
        unittest.main()
