from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from itertools import chain, repeat
from pathlib import Path
import runpy
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

LSE = runpy.run_path(str(Path(__file__).with_name('lse-receipt.py')))
ADD, ABI, OPS = LSE['PROBES'][0]


def trace(flag, *path):
    states = chain(path, repeat(path[-1]))
    current = [next(states)]
    return LSE['executed_mode'](lambda: current[0], lambda: current.__setitem__(0, next(states)),
                                lambda _: flag, ADD, OPS)


class LseReceipt(unittest.TestCase):
    def test_follows_the_taken_helper_not_the_symbol_lookup(self):
        alias = 'compiler_builtins::outline::add'
        common = ((ADD, 0x200, ('bl __aarch64_ldadd8_relax@plt', 'ret')),
                  (ABI + '@plt', 0x300, ('br x17', 'nop')),
                  (alias, 0x104, ('ldrb w8, [x8, #2164]', 'cbz w8, 0x118',
                                  'ldadd x0, x0, [x1]', 'ret', 'mov x16, x0', 'ldxr x0, [x1]')),
                  (alias, 0x108, ('cbz w8, 0x118', 'ldadd x0, x0, [x1]')))
        fast = (alias, 0x10c, ('ldadd x0, x0, [x1]', 'ret'))
        slow = (alias, 0x118, ('ldxr x0, [x1]', 'add x17, x0, x16'))
        self.assertEqual(trace(1, *common, fast), 'on')
        self.assertEqual(trace(0, *common, slow), 'off')
        self.assertEqual(trace(1, *common, slow), 'unknown')
        self.assertEqual(trace(0, slow), 'unknown')
        self.assertEqual(trace(1, *common, (ABI, 0x500, fast[2])), 'unknown')

    def test_resolves_probe_addresses_before_entering_a_helper(self):
        debugger = Mock()
        debugger.parse_and_eval.side_effect = [0x100, 0x200, 0x300]
        debugger.selected_frame.return_value.pc.side_effect = [0x100, 0x200, 0x300]
        continues = []

        def execute(command, **_):
            if command == 'continue':
                self.assertEqual(debugger.parse_and_eval.call_count, 3)
                continues.append(command)
                if len(continues) == 4:
                    debugger.events.exited.connect.call_args.args[0](SimpleNamespace(exit_code=0))

        debugger.execute.side_effect = execute
        output = StringIO()
        with patch.dict(LSE['observe'].__globals__, {'executed_mode': Mock(return_value='off')}):
            with redirect_stdout(output), redirect_stderr(StringIO()):
                LSE['observe'](debugger)
        self.assertEqual(output.getvalue(), 'lse-receipt off\n')

    def test_inline_is_distinct_from_outline(self):
        self.assertEqual(trace(0, (ADD, 0x200, ('ldadd x0, x0, [x1]', 'ret'))), 'inline-lse')
        self.assertEqual(trace(0, (ADD, 0x200, ('ldxr x0, [x1]', 'add x17, x0, x16'))), 'inline-llsc')

    def test_refuses_a_mismatched_or_unknown_pair(self):
        for states in (['on', 'on'], ['inline-lse', 'inline-lse']):
            LSE['require_match'](states)
        for states in (['on', 'off'], ['on', 'inline-lse'], ['unknown', 'unknown'], []):
            with self.assertRaises(ValueError):
                LSE['require_match'](states)


if __name__ == '__main__':
    unittest.main()
