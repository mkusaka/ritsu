"""Small fixtures for the disassembler, Callgrind and strace joins."""
import runpy
from collections import Counter
from pathlib import Path
import unittest

MAP = runpy.run_path(str(Path(__file__).with_name("cost-map.py")))
ASM = """\
0000000000400000 <work>:
  400000: b.eq 400010 <work+0x10>  // b.none
  400004: ldaddal x0, x1, [x2]
  400008: cbnz x1, 400004 <work+0x4>
  40000c: bl 400020 <read@plt>
  400010: ret
0000000000400020 <read@plt>:
  400020: br x17
"""
PROFILE = """\
positions: instr line
events: Ir
summary: 14
cob=(1) /tmp/build/cost-work
ob=(1)
fn=(10) work
0x400000 12 2
+4 * 4
+4 * 4
+4 +1 1
cfn=(11) read
calls=1 0x400020 1
* * 1
+4 * 2
ob=(1)
fn=(11)
0x400020 1 1
"""


class CostMap(unittest.TestCase):
    def setUp(self):
        self.code = MAP["disassemble"](ASM.splitlines())

    def test_back_edge_and_unknown_plt(self):
        stack = MAP["frames"]("""\
00000001 00000001 00000001 FDE cie=00000000 pc=0000000000400000..0000000000400014
    LOC           CFA
0000000000400000 sp+0
0000000000400004 sp+16
""".splitlines(), False)
        stats, edges, boundaries = MAP["assembly_map"](self.code, stack)
        self.assertEqual(stats[0x400000], (5, 1, 0, 0, 0, 0, 0, 16, 2, 5, 1))
        self.assertEqual(stats[0x400020][5:7], (1, 0))
        self.assertEqual(MAP["reached"]([0x400000], edges), {0x400000, 0x400020})
        self.assertEqual(boundaries[0x400000], {"?", "read"})

    def test_relative_sites_and_inclusive_cost(self):
        sites = Counter(), Counter()
        own, inclusive, rmw, fence = MAP["callgrind"](PROFILE.replace("calls=1 0x400020", "calls=92 +20").splitlines(),
                                                     self.code, sites=sites)
        hits, arcs = sites
        self.assertEqual(hits[0x400000, 0x40000C], 1)
        self.assertEqual(arcs, {(0x400000, 0x40000C, 0x400020): 1})
        self.assertEqual(own, {0x400000: 13, 0x400020: 1})
        self.assertEqual(inclusive[0x400000], 14)
        self.assertEqual(rmw.total(), 4)
        self.assertEqual(fence.total(), 0)
        # Removing linked-object identity must not join unrelated DSOs by address.
        with self.assertRaisesRegex(ValueError, "no Callgrind instruction addresses"):
            MAP["callgrind"](PROFILE.replace("cost-work", "libc.so.6").splitlines(), self.code)

    def test_ordered_load_and_lock_arc_are_counted_separately(self):
        code = MAP["disassemble"](ASM.replace("ldaddal", "ldar").splitlines())
        locks, ordered = Counter(), Counter()
        profile = PROFILE.replace("(11) read", "(11) std::Mutex::lock_contended")
        _, _, rmw, _ = MAP["callgrind"](profile.splitlines(), code, lock_calls=locks,
                                            ordered_access=ordered)
        self.assertEqual(locks, {"std::Mutex::lock_contended": 1})
        self.assertEqual(ordered.total(), 4)
        self.assertEqual(rmw.total(), 0)

    def test_x86_implicit_atomic_and_fence(self):
        make = MAP["Insn"]
        self.assertTrue(make(10, "xchg", "%rax,(%rbx)").rmw)
        self.assertTrue(make(12, "lock", "cmpxchg %rax,(%rbx)").rmw)
        self.assertFalse(make(14, "xchg", "%rax,%rax").rmw)
        self.assertTrue(make(16, "mfence", "").fence)

    def test_trace_summary_and_signed_differences(self):
        trace = MAP["trace_counts"]("""\
  75.00 0.000003 1 3 2 read
  25.00 0.000001 1 1 write
 100.00 0.000004 1 4 2 total
""")
        self.assertEqual(trace, {"read": 3, "write": 1})
        self.assertEqual(MAP["scaled"](trace, trace + Counter(read=1), 2), {"read": .5, "write": 0})
        with self.assertRaisesRegex(ValueError, "incomplete strace"):
            MAP["trace_counts"]("50.00 0.000001 1 1 read")


if __name__ == "__main__":
    unittest.main()
