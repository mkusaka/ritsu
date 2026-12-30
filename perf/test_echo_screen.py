"""Exercise the published dispatch and its result reader without running timings."""
from contextlib import redirect_stdout
from io import StringIO
import os
from pathlib import Path
import re
import runpy
import subprocess
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import baseline

HERE = Path(__file__).resolve().parent
GATE = runpy.run_path(str(HERE / "echo-screen.py"))


def dispatch_inputs():
    doc = (HERE.parent / "docs/echo-cost.md").read_text()
    script = re.search(r"```sh\n(for runner in .*?\ndone)\n```", doc, re.S)[1]
    # A shell function consumes gh; this neither fetches nor dispatches anything.
    text = subprocess.check_output(["bash", "-ec", "gh() { printf 'DISPATCH\\n'; printf '%s\\n' \"$@\"; }\n" + script],
                                   text=True, env=os.environ | {"REF": "trial-fixture"})
    for command in text.split("DISPATCH\n")[1:]:
        args = command.splitlines()
        assert args[:6] == ["workflow", "run", "prototype.yml", "--repo", "mkusaka/ritsu", "--ref"]
        assert args[6] == "trial-fixture" and args[7::2] == ["-f"] * (len(args[8::2]))
        yield dict(item.split("=", 1) for item in args[8::2])


class EchoScreen(unittest.TestCase):
    def test_actual_dispatch_produces_six_qualified_artifacts(self):
        def sample(case, arm, cpus):
            self.assertEqual(cpus, ([0, 1], [2, 3]))
            name = case[0]
            if name == "rest-burst-64":
                self.assertEqual(case, (name, 64, 64, "=rest-burst", "plain"))
            return dict(cpu_us=4, p99_us=120, p999_us=200, launch_p99_us=12,
                        near=.875, per_second=GATE["TRAFFIC"][name] or 50_000)

        def rescue(scene, arm, cpus, counters=False):
            if counters:
                return dict(call_fraction=float(arm != GATE["LAZY"]), patrol_fraction=float(arm == GATE["LAZY"]))
            return dict(p99_us=1100, p999_us=1300)

        with TemporaryDirectory() as tmp, patch.multiple(
            baseline, build=lambda: None, build_prototypes=lambda *a, **kw: None,
            run=lambda *a, **kw: None, processors=lambda: ([0, 1], [2, 3]),
            socket_sample=sample, rescue_probe=rescue,
        ), redirect_stdout(StringIO()) as output:
            root = Path(tmp)
            args = list(dispatch_inputs())
            self.assertEqual([row["runner"] for row in args], ["ubuntu-24.04", "github-arm64"])
            for arch, inputs in zip(GATE["MACHINES"], args, strict=True):
                for name, value in dict(groups='["any"]', hosts='[1,2,3]', rounds="8", workers="2",
                                        window="10000", checks="true").items():
                    self.assertEqual(inputs[name], value)
                for host in (1, 2, 3):
                    out = root / arch / f"baseline-any-{host}"
                    opts = SimpleNamespace(group="any", runtimes=tuple(inputs["runtimes"].split(",")),
                                           only=inputs["only"], out=out, rounds=8, host=host)
                    self.assertFalse(baseline.measure(opts))
                    machine = GATE["MACHINES"][arch]
                    (out / "environment.txt").write_text(
                        f'{"a" * 40}\nhost: {machine}-unknown-linux-gnu\nrelease: 1.101.0\n')
            data = GATE["load"](root)
            self.assertTrue(GATE["screen"](data, "c33085b0"))
            for host in data["arm64"]:
                for i in range(8):
                    host["single-20000-64", GATE["JOINED"], i]["cpu_us"] = 4.4
            self.assertFalse(GATE["screen"](data, "c33085b0"))
            for host in data["arm64"]:
                del host["blocked-worker-first", GATE["JOINED"], 0]["call_fraction"]
            with self.assertRaisesRegex(ValueError, "missing or wrong rescue attribution"):
                GATE["screen"](data, "c33085b0")
            (root / "arm64/baseline-any-3/any.csv").unlink()
            with self.assertRaises(FileNotFoundError):
                GATE["load"](root)
        lines = output.getvalue().splitlines()
        for prefix in ("All six artifacts", "x64 rest-burst-64:", "arm64 single-20000-64:"):
            print("fixture:", next(line for line in lines if line.startswith(prefix)))
        print("fixture:", next(line.strip() for line in lines if "median 1.100: miss" in line))
        print("fixture: pass on qualified pairs; miss on CPU regression; no verdict on missing help or host")


if __name__ == "__main__":
    unittest.main()
