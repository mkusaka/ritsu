"""Pure checks for calibration, verdicts, incomplete inputs and limit changes."""
import contextlib
import io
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
                              boot=str(i), github=True, callgrind="same", libc="same", rounds=runs,
                              calibration_rounds=gate.REPEATS))
        table, _ = gate.calibrate(hosts)
        k = "x86_64", gate.RUST, "join", "ritsu", "allocations"
        self.assertEqual((table[k]["value"], table[k]["tolerance"], table[k]["level"]), (100, 5, "deny"))
        self.assertEqual(table[(*k[:3], "proto-lazy", k[4])]["level"], "allow")
        with self.assertRaisesRegex(ValueError, "distinct runner"):
            gate.calibrate([hosts[0]] * gate.HOSTS)

    def test_failed_arm_holdout_keeps_counts_but_does_not_qualify(self):
        k = "aarch64", gate.RUST, "h2-stream", "ritsu", "instructions"
        row = dict(zip(gate.FIELDS, (*k, 100, 0, "deny"), strict=True))
        with patch.object(gate, "verify", return_value=["over [deny] h2-stream"]):
            with contextlib.redirect_stdout(io.StringIO()) as output:
                gate.qualify_arches([{"architecture": "aarch64"}], {k: row}, {})
            self.assertIn("report only; no limits qualified", output.getvalue())
            self.assertEqual((row["value"], row["tolerance"], row["level"]), (100, 0, "allow"))
            with self.assertRaisesRegex(ValueError, "x86_64: 1 unchanged"):
                gate.qualify_arches([{"architecture": "x86_64"}], {}, {})

    def test_verdicts_limits_and_exact_update_command(self):
        arch, compiler = "x86_64", gate.RUST
        k = arch, compiler, "notify", "ritsu", "rmw"
        row = dict(zip(gate.FIELDS, (*k, 100, 2, "deny"), strict=True))
        table = {k: row}
        profiles = {gate.profile_key(k): {"notify": 100}}
        lowered = {}

        def check(value, level="deny"):
            observed = {"notify/ritsu": [{"rmw": value}, {"rmw": {"notify": value}}]} if value is not None else {}
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                failure = gate.check_round(arch, compiler, observed, table, profiles, quiet=True,
                                           lowered=lowered, overrides={"notify": level})
            return failure, output.getvalue()

        self.assertEqual(check(102), (False, ""))
        self.assertTrue(check(103)[0])
        self.assertIn("old 100, new 103, difference +3", check(103)[1])
        self.assertIn("notify +3", check(103)[1])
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


if __name__ == "__main__":
    unittest.main()
