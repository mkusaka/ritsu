#!/usr/bin/env python3
"""Planted faults and look-alikes for the profile policy and native decoders."""

import contextlib
import gzip
import io
import json
import os
import runpy
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from prof_decode import InstrumentsExport, perf_samples, samply_samples, xctrace_samples, xctrace_scheduler

HERE = Path(__file__).resolve().parent
TOOL = HERE / "prof-assert.py"
P = runpy.run_path(str(TOOL))


def row(leaf, n=1000, mode="user", root="root", broken=False, weight=None):
    return ["worker 12/13", mode, [leaf, root], broken, n, weight if weight is not None else n]


def profile(*rows, lost=0):
    return dict(version=1, workload=["probe"], settings=["Linux", "x86_64", "cycles", True, "user+kernel", "cycles", 997],
                host="host", sha256="binary", lost=lost, rows=rows)


def save(root, name, p):
    out = root / name
    out.mkdir()
    (out / "profile.json").write_text(json.dumps(p))
    return out


class Corpus(unittest.TestCase):
    def test_cpu_clock_fallback_is_a_separate_event(self):
        calls = []

        def probe(options):
            calls.append(options)
            return options == ["-e", "cpu-clock"], "test diagnostic"

        event, scope, errors = P["choose_event"](probe, "cycles")
        self.assertEqual((event, scope), ("cpu-clock", "user+kernel"))
        self.assertEqual(calls, [["-e", "cycles"], ["-e", "cycles:u"], ["-e", "cpu-clock"]])
        self.assertEqual(len(errors), 2)
        self.assertEqual(P["choose_event"](lambda _: (False, "denied"), "cpu-clock")[:2], (None, None))

    def test_perf_substitution_cannot_be_labelled_cycles(self):
        def run(command, **_):
            output = "task-clock\n" if command[1] == "evlist" else ""
            return subprocess.CompletedProcess(command, 0, output, "")

        with tempfile.TemporaryDirectory() as tmp, patch.object(subprocess, "run", side_effect=run) as mock:
            out = Path(tmp)
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaisesRegex(ValueError, "cannot open"):
                P["linux_capture"](out, ["must-not-run"], "cycles", False, "dwarf")
            self.assertIn("perf did not record cycles (evlist: task-clock)", (out / "perf-probes.txt").read_text())
            self.assertFalse(any("must-not-run" in call.args[0] for call in mock.call_args_list))

    def test_cycle_share_is_weighted_and_not_inclusive(self):
        rule = dict(kind="share", symbol="probe::extra*", max=5, margin=1)
        controls = [(({"probe::extra": 4.3}, 0), ({"probe::extra": 4.1}, 0))]
        for planted, result in ((3, "pass"), (5, "inconclusive"), (7, "over")):
            with self.subTest(planted=planted):
                p = profile(row("probe::extra", 5, weight=planted),
                            row("work", 1000, root="probe::extra::caller", weight=100 - planted),
                            row("probe::extra", 1000, mode="kernel"))
                self.assertEqual(P["evaluate"](rule, p, controls, {})[0], result)
        p = profile(row("other", 1000))
        self.assertEqual(P["evaluate"](rule, p, controls, {})[0], "not found")
        p = profile(row("probe::extra", 999))
        self.assertEqual(P["evaluate"](rule, p, controls, {})[0], "inconclusive")
        p = profile(row("probe::extra", 1000))
        noisy = [(({"probe::extra": 2}, 0), ({"probe::extra": 4}, 0))]
        self.assertEqual(P["evaluate"](rule, p, noisy, {})[0], "inconclusive")
        for mode, event in (("user", "cpu-clock"), ("unclassified", "cycles")):
            p = profile(row("probe::extra", mode=mode))
            p["settings"][2] = event
            self.assertEqual(P["evaluate"](rule, p, controls, {})[0], "inconclusive")

    def test_stack_requires_a_strict_descendant(self):
        rule = dict(kind="below", symbol="*futex*", parent="wake")
        for parent, result in (("wake", "over"), ("unrelated_wake", "pass")):
            p = profile(row("wake", root="main"), row("do_futex", 1, "kernel", parent))
            self.assertEqual(P["evaluate"](rule, p, [], {})[0], result)
        p = profile(row("wake", root="futex_is_the_caller"), row("kwork", 1, "kernel"))
        self.assertEqual(P["evaluate"](rule, p, [], {})[0], "pass")
        p = profile(*p["rows"], row("", 1))
        self.assertEqual(P["evaluate"](rule, p, [], {})[0], "inconclusive")
        p = profile(row("other", root="main"), row("do_futex", 1, "kernel"))
        self.assertEqual(P["evaluate"](rule, p, [], {})[0], "not found")

    def test_quality_union_and_weight(self):
        rows = [row("good", 94), row("", 3), row("known", 3, broken=True)]
        self.assertTrue(P["quality"]([row("good", 95), row("", 5, broken=True)], callers=True)[0])
        self.assertTrue(P["quality"](rows)[0])
        self.assertFalse(P["quality"](rows, callers=True)[0])
        self.assertFalse(P["quality"]([row("good", 94), row("", 6)])[0])
        self.assertFalse(P["quality"]([row("good", 99), row("", 1, weight=50)])[0])
        self.assertFalse(P["quality"]([row("good")], lost=1)[0])
        self.assertFalse(P["quality"]([])[0])

    def test_same_capture_can_find_self_growth_but_not_a_caller(self):
        rules = dict(kind="share", symbol="hot", max=5, margin=1)
        control = [(({"hot": 2}, 0), ({"hot": 2.2}, 0))]
        for dose, status in ((30, "pass"), (70, "over")):
            p = profile(row("hot", dose, root="", broken=True), row("background", 1000 - dose),
                        row("futex", 100, "kernel", "wake", broken=True))
            self.assertEqual(P["evaluate"](rules, p, control, {})[0], status)
            self.assertEqual(P["evaluate"](dict(kind="below", parent="wake", symbol="futex"), p, [], {})[0], "inconclusive")
        resolved_k = row("futex", 100, "kernel", "wake")
        stack_rule = dict(kind="below", parent="wake", symbol="futex")
        self.assertEqual(P["evaluate"](stack_rule, profile(row("background"), resolved_k), [], {})[0], "over")
        sibling = row("futex", 100, "kernel", "other")
        self.assertEqual(P["evaluate"](stack_rule, profile(row("wake"), sibling), [], {})[0], "pass")

    def test_counts_and_cli_levels(self):
        rule = dict(name="switches", kind="count", metric="context-switches", max=1)
        env = dict(os.environ, GITHUB_ACTIONS="true", PROF_ASSERT_LEVEL="allow")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            sample = save(root, "p", profile())
            rules, counts = root / "rules.json", root / "counts.json"
            rules.write_text(json.dumps([rule]))
            base = [sys.executable, str(TOOL), "check", str(sample), "--rules", str(rules), "--counts", str(counts)]
            for count, options, status, rc in (
                (100, [], "pass", 0), (101, [], "", 0),
                (101, ["--level", "warn"], "over [warn]", 0),
                (101, ["--level", "allow", "--level", "switches=deny"], "over [deny]", 1),
                (None, [], "inconclusive [allow]", 0),
                (None, ["--level", "deny"], "inconclusive [deny]", 1),
                (None, ["--level", "deny", "--unknown", "report"], "inconclusive [deny]", 0),
            ):
                with self.subTest(count=count, options=options):
                    counts.write_text(json.dumps(dict(operations=100, counts={"context-switches": count}, source="fixture")))
                    result = subprocess.run([*base, *options], env=env, capture_output=True, text=True)
                    self.assertEqual(result.returncode, rc, result.stderr)
                    if not status:
                        self.assertEqual(result.stdout, "")
                        continue
                    self.assertIn(status, result.stdout)
                    if rc:
                        self.assertIn("::error::", result.stdout)
                    if "over [warn]" == status:
                        self.assertIn("::warning::", result.stdout)
                        self.assertIn("limit 1/op; spread n/a", result.stdout)
                        self.assertIn("rerun:", result.stdout)

    def test_diff_uses_duplicate_spread_and_never_compares_events(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            paths = [save(root, str(i), profile(row("<work [T; 1]>", n, root="", broken=True), row("background", 1000 - n)))
                     for i, n in enumerate((100, 120, 131))]
            cmd = [sys.executable, str(TOOL), "diff", str(paths[0]), str(paths[1]), "--control", *map(str, paths[:2])]
            flat = subprocess.run(cmd, capture_output=True, text=True)
            self.assertEqual(flat.returncode, 0, flat.stderr)
            self.assertIn("0 of 2 functions", flat.stdout)
            cmd[4] = str(paths[2])
            out = subprocess.run(cmd, check=True, capture_output=True, text=True).stdout
            self.assertIn("<work [T; 1]>: 10.00% -> 13.10% | +3.10 pp | 2.00 pp", out)
            wrong = profile(row("work"))
            wrong["settings"][2] = "cpu-clock"
            cmd[4] = str(save(root, "wrong", wrong))
            result = subprocess.run(cmd, capture_output=True, text=True)
            self.assertEqual(result.returncode, 2)
            self.assertIn("same workload", result.stderr)

    def test_perf_format_respects_mode_period_thread_and_lost_samples(self):
        fixture = """worker  10/11    U   0.001001:      300 cycles:
            000000001addbeef <T as f::G>::work::h0123456789abcdef (/tmp/probe (deleted))
            0000000010000100 root (/tmp/probe)

worker  10/12    K   0.002001:       20 cycles:
            000000001addfeed futex ([kernel.kallsyms])
            0000000010000100 wake (/tmp/probe)

worker  10/12    K   0.002010:        1 sched:sched_wakeup: comm=woken pid=11
worker  10/11    U   0.003000:    30000 offcpu-time:
            0000000010000100 root (/tmp/probe)

worker  10/11        0.004000:        1 cycles: 0000000011112121 [unknown] ([unknown])
PERF_RECORD_LOST lost 3
"""
        p = perf_samples(io.StringIO(fixture), "cycles")
        self.assertEqual(p.records()[0], ["worker 10/11", "user", ("<T as f::G>::work", "root"), False, 1, 300])
        self.assertEqual(p.records()[1][1], "kernel")
        self.assertEqual(p.records()[2], ["worker 10/11", "unclassified", ("",), True, 1, 1])
        self.assertEqual(dict(p.wakes), {"worker 10/12": 1})
        self.assertEqual(dict(p.off_cpu), {"worker 10/11": 30000})
        self.assertEqual(p.lost, 3)

    def test_samply_address_lookup_and_cpu_delta(self):
        uuid = "12345678" * 4
        thread = dict(name="worker", pid=10, tid=11, stringArray=["0x10", "0x20", "Truncated stack"],
                      frameTable=dict(address=[16, 32, None], func=[0, 1, 2]),
                      funcTable=dict(name=[0, 1, 2], resource=[0, 0, -1]), resourceTable=dict(lib=[0]),
                      stackTable=dict(frame=[1, 0, 2], prefix=[None, 0, 1]),
                      samples=dict(stack=[1, 1, 2, None], threadCPUDelta=[2, 3, 4, 0]))
        p = dict(meta=dict(sampleUnits=dict(threadCPUDelta="µs")), threads=[thread],
                 libs=[dict(debugName="probe", breakpadId=uuid + "0")])
        syms = dict(string_table=["leaf", "root"], data=[dict(debug_name="probe", debug_id=uuid,
                    known_addresses=[[16, 0], [32, 1]], symbol_table=[dict(symbol=0), dict(symbol=1)])])
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "profile.json.gz"
            path.write_bytes(gzip.compress(json.dumps(p).encode()))
            path.with_suffix(".syms.json").write_text(json.dumps(syms))
            data = samply_samples(path)
            self.assertEqual(data.records(), [
                ["worker 10/11", "unclassified", ("leaf", "root"), False, 2, 5000],
                ["worker 10/11", "unclassified", ("", "leaf", "root"), True, 1, 4000],
            ])
            self.assertFalse(P["quality"](data.records())[0])

    def test_xctrace_export_resolves_refs_and_ignores_other_processes(self):
        thread = '<thread id="2" fmt="worker (probe, pid: 99)"><tid>13</tid></thread><process id="3"><pid>99</pid></process>'
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "export.xml"

            def table(index, cols, rows):
                schema = ("<schema>" + "".join(f"<col><mnemonic>{col}</mnemonic></col>" for col in cols.split())
                          + "</schema>") if cols else ""
                return f'<node xpath="/table[{index}]">' + schema + "".join(f"<row>{r}</row>" for r in rows) + "</node>"

            samples = table(1, "thread process weight stack", [
                thread + '<weight id="4">1000000</weight><backtrace id="5"><frame id="6" name="work"/><frame name="root"/></backtrace>',
                '<thread ref="2"/><process ref="3"/><weight ref="4"/><backtrace ref="5"/>',
                '<thread ref="2"/><process><pid>111</pid></process><weight ref="4"/><backtrace ref="5"/>',
                '<thread ref="2"/><process ref="3"/><weight ref="4"/><backtrace><frame ref="6"/><truncated/></backtrace>',
            ])
            states = table(2, "", [
                '<start-time>1</start-time><thread ref="2"/><thread-state>Blocked</thread-state><duration>1001</duration><process ref="3"/>',
                '<start-time>2</start-time><thread ref="2"/><thread-state>Running</thread-state><duration>2000</duration><process ref="3"/>',
            ])
            switches = table(3, "", ['<event-time>2</event-time><thread ref="2"/><sched-event>Runnable</sched-event><process ref="3"/>'])
            path.write_text("<trace-query-result>" + samples + states + switches + "</trace-query-result>")
            export = InstrumentsExport(path, ["time-profile", "thread-state", "context-switch"])
            data = xctrace_samples(export, "time-profile", "99")
            self.assertEqual(data.records()[0], ["worker [tid 13]", "unclassified", ("work", "root"), False, 2, 2000000])
            self.assertTrue(data.records()[1][3])
            self.assertEqual(xctrace_scheduler(export, "99", data), (True, True))
            self.assertEqual(data.off_cpu.total(), 1001)
            self.assertEqual(data.wakes.total(), 1)
            with contextlib.redirect_stdout(io.StringIO()) as out:
                p = profile(*data.records())
                self.assertEqual(P["report"](p), 0)
            self.assertIn("Caller quality: inconclusive", out.getvalue())


if __name__ == "__main__":
    unittest.main()
