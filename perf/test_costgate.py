"""Pure checks for calibration, verdicts, incomplete inputs and limit changes."""
import contextlib
import io
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import costgate as gate


class CostGate(unittest.TestCase):
    def test_trace_window_excludes_markers_and_counts_split_calls_once(self):
        trace = [
            '17 execve("cost-work", [], []) = 0',
            '17 write(1, "costgate:start\\n", 15) = 15',
            '17 futex(0x12, FUTEX_WAIT, 0, NULL <unfinished ...>',
            '18 read(3, "test", 4) = 4',
            '17 <... futex resumed>) = 0',
            '17 write(1, "costgate:end\\n", 13) = 13',
            '17 exit_group(0) = ?',
        ]
        self.assertEqual(gate.syscall_window(trace), {"futex": 1, "read": 1})
        with self.assertRaises(ValueError):
            gate.syscall_window(trace[:4])

    def test_calibration_uses_all_four_boots_and_full_spread(self):
        hosts = []
        for i in range(gate.HOSTS):
            runs = [{f"{op}/{core}": [{unit: 100 + i + j for unit in gate.UNITS}, {}]
                     for op in gate.OPERATIONS for core in gate.CORES} for j in range(gate.REPEATS)]
            hosts.append(dict(architecture="x86_64", compiler=gate.RUST, n=gate.N, revision="same",
                              boot=str(i), github=True, callgrind="same", libc="same", digest="same", counted_digest="same",
                              window=gate.WINDOW, rounds=runs,
                              calibration_rounds=gate.REPEATS))
        table, _ = gate.calibrate(hosts)
        k = "x86_64", gate.RUST, "join", "ritsu", "allocations"
        self.assertEqual((table[k]["value"], table[k]["tolerance"], table[k]["level"]), (100, 5, "allow"))
        self.assertTrue(gate.can_deny("join", "ritsu", "allocations", 0))
        self.assertEqual(table[(*k[:3], "proto-lazy", k[4])]["level"], "allow")
        with self.assertRaisesRegex(ValueError, "distinct runner"):
            gate.calibrate([hosts[0]] * gate.HOSTS)

    def test_only_named_self_instructions_are_report_only(self):
        profile = {"[libc.so.6] _int_free_maybe_consolidate.part.0": 44,
                   "[libc.so.6] __memcmp_avx2_movbe": 10,
                   "[ld-linux-aarch64.so.1] _dl_find_dso_for_object": 20,
                   "[libc.so.6] syscall": 9, "runtime::malloc": 111,
                   "<std::time::Instant>::checked_add": 30}
        gated, report = gate.split_instructions(profile)
        self.assertEqual(sum(report.values()), 74)
        self.assertEqual(gated, {"[libc.so.6] syscall": 9, "runtime::malloc": 111,
                                 "<std::time::Instant>::checked_add": 30})

    def test_arm_qualifies_exact_costs_without_waiving_noisy_ones(self):
        ops = {"h2-stream": (), "spawn": ()}
        arch = "aarch64"
        keys = [(arch, gate.RUST, op, "ritsu", unit) for op in ops for unit in gate.UNITS]
        table = {k: dict(zip(gate.FIELDS, (*k, 100, 0, "deny", "off"), strict=True)) for k in keys}
        original = {unit: 100 for unit in gate.UNITS}
        rounds = [{"h2-stream/ritsu": [original, {}], "spawn/ritsu": [original, {}]}] * 3
        held_out = {"h2-stream/ritsu": [original | {"rmw": 101}, {}],
                    "spawn/ritsu": [original | {"syscalls": 102}, {}]}
        with patch.object(gate, "OPERATIONS", ops), contextlib.redirect_stdout(io.StringIO()) as output:
            gate.qualify_arm([{"rounds": [*rounds, held_out]}], table)
        for k, row in table.items():
            op, unit = k[2], k[4]
            noisy = op == "h2-stream" and unit in ("instructions", "rmw") or op == "spawn" and unit == "syscalls"
            self.assertEqual(row["level"], "allow" if noisy else "deny")
            if noisy:
                self.assertIn(f"{op}/{unit}", output.getvalue())
            self.assertEqual((row["value"], row["tolerance"]), (100, 0))

    def test_arm_dispatch_mode_must_match_the_ledger(self):
        key = ("aarch64", gate.RUST, "h2-stream", "ritsu", "instructions")
        gate.match_modes({"off"}, {key: {"atomic_mode": "off"}})
        with self.assertRaisesRegex(ValueError, "incomparable ARM64"):
            gate.match_modes({"on"}, {key: {"atomic_mode": "off"}})
        with self.assertRaisesRegex(ValueError, "incomparable ARM64"):
            gate.match_modes({"unobserved"}, {})

    def test_arm_compare_pins_both_revisions_and_refuses_modes(self):
        opts = SimpleNamespace(revisions=("base", "head"), out=None)

        def archive(ref, root, *, extra):
            self.assertEqual([path.name for path in extra], ["cost_gate.rs"])
            root.mkdir()
            return ref

        for other in ("on", "off", "unknown"):
            with self.subTest(other=other), patch.object(gate.platform, "machine", return_value="aarch64"), \
                    patch.dict(gate.MAP, archived=archive), patch.object(gate, "sample", side_effect=[
                        {"revision": "base", "atomic_mode": "on", "rounds": []},
                        {"revision": "head", "atomic_mode": other, "rounds": []},
                    ]) as sample, contextlib.redirect_stdout(io.StringIO()) as output:
                if other == "on":
                    gate.compare(opts)
                    self.assertIn("base -> head (1.100.0, on", output.getvalue())
                else:
                    with self.assertRaisesRegex(ValueError, "incomparable ARM64 atomic modes"):
                        gate.compare(opts)
                    self.assertEqual(output.getvalue(), "")
                configs = [c.kwargs for c in sample.call_args_list]
                self.assertEqual([config["compiler"] for config in configs], ["1.100.0", "1.100.0"])
                self.assertEqual(configs[0]["root"], configs[1]["root"])

    def test_instruction_band_does_not_rebase_or_relax_other_counters(self):
        arch, compiler = "x86_64", gate.RUST
        op = "notify"
        k = arch, compiler, op, "ritsu", "instructions"
        row = dict(zip(gate.FIELDS, (*k, 101, 0, "deny", "n/a"), strict=True))
        table = {k: row}
        lowered = {}

        def check(unit, count, rows):
            with contextlib.redirect_stdout(io.StringIO()) as output:
                failed = gate.check_round(arch, compiler, {f"{op}/ritsu": [{unit: count}, {}]},
                                          rows, {}, quiet=True, lowered=lowered)
            return failed, output.getvalue()

        self.assertEqual(check("instructions", 101, table), (False, ""))
        for count in (102, 103):
            failed, output = check("instructions", count, table)
            self.assertFalse(failed)
            self.assertIn("over [warn]", output)
            self.assertIn("deny above 103", output)
        self.assertTrue(check("instructions", 104, table)[0])
        self.assertTrue(check("instructions", None, table)[0])
        self.assertEqual((row["value"], lowered), (101, {}))
        self.assertTrue(list(gate.limits_reason(table, {k: row | {"value": 102}})))
        for unit in ("rmw", "allocations", "reallocations", "bytes", "syscalls"):
            with self.subTest(unit=unit):
                self.assertTrue(check(unit, 102, {(*k[:-1], unit): row | {"unit": unit}})[0])

    def test_verdicts_limits_and_exact_update_command(self):
        arch, compiler = "x86_64", gate.RUST
        k = arch, compiler, "notify", "ritsu", "rmw"
        row = dict(zip(gate.FIELDS, (*k, 100, 2, "deny", "n/a"), strict=True))
        table = {k: row}
        profiles = {gate.profile_key(k): {"notify": 100}}
        lowered = {}

        def check(value, level="deny"):
            observed = {"notify/ritsu": [{"rmw": value}, {"rmw": {"notify": value}}]} if value is not None else {}
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                failure = gate.check_round(arch, compiler, observed, table, profiles, quiet=True,
                                           lowered=lowered, overrides={"notify": level}, base="origin/main")
            return failure, output.getvalue()

        self.assertEqual(check(102), (False, ""))
        self.assertTrue(check(103)[0])
        self.assertIn("old 100, new 103, difference +3", check(103)[1])
        self.assertIn("notify +3", check(103)[1])
        self.assertIn(f"python3 scripts/ir-debug.py --costgate --toolchain {compiler} --against origin/main -- notify", check(103)[1])
        self.assertIn("record target/costgate/receipts --update --reason", check(103)[1])
        self.assertIn("over [warn]", check(103, "warn")[1])
        self.assertEqual(check(103, "allow"), (False, ""))
        self.assertIn("not found [deny]", check(None)[1])
        self.assertIn("inconclusive [deny]", check(-1)[1])
        self.assertIn("lower: ", check(97)[1])
        self.assertEqual(lowered[k][0]["value"], 97)
        self.assertEqual(list(gate.limits_reason(table, {k: row | {"value": 98, "tolerance": 5}})), [gate.profile_key(k)])
        self.assertEqual(list(gate.limits_reason(table, {k: row | {"level": "allow"}})), [gate.profile_key(k)])
        self.assertFalse(list(gate.limits_reason(table, {k: lowered[k][0]})))
        self.assertFalse(list(gate.limits_reason({k: row | {"level": "allow"}}, {k: row | {"value": 101}})))


if __name__ == "__main__":
    unittest.main()
