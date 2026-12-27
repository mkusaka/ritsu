"""Count server syscalls under tracing. Never use traced latency as a baseline."""
import json
import subprocess
import tempfile
from pathlib import Path

import defaults


class ServerTrace(defaults.Child):
    output = None

    def __init__(self, cpus, program, *args):
        self.traced = Path(program).name == "defaults_server"
        if self.traced:
            super().__init__(cpus, "strace", "-f", "-qq", "-c", "-o",
                             self.output, program, *args)
        else:
            super().__init__(cpus, program, *args)

    def close(self):
        if not self.traced:
            return super().close()
        # EOF also stops a server whose client failed before quit.
        self.process.stdin.close()
        try:
            code = self.process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.process.terminate()
            self.process.wait()
            raise
        if code:
            raise RuntimeError(f"traced server exited with {code}")


def counts(path):
    result = {}
    for line in path.read_text().splitlines():
        fields = line.split()
        if len(fields) not in (5, 6) or not fields[3].isdigit() or fields[-1] == "total":
            continue
        calls = int(fields[3])
        errors = int(fields[4]) if len(fields) == 6 else 0
        result[fields[-1]] = [calls, errors]
    return result


def run():
    cpus = defaults.cpu_sets()
    case, = (c for c in defaults.GROUPS["throughput"]
             if c["conns"] == 1000 and c["payload"] == 64 and c["load"] == "closed")
    child = defaults.Child
    try:
        defaults.Child = ServerTrace
        with tempfile.TemporaryDirectory() as directory:
            ServerTrace.output = Path(directory) / "counts"
            variants = ["mutex-worker", "tokio"]
            for n in range(4):
                for name in variants:
                    sample = defaults.sample(case, name, cpus, 500, 5000)
                    calls = counts(ServerTrace.output)
                    if not any(k.startswith("epoll_") for k in calls):
                        raise RuntimeError(ServerTrace.output.read_text())
                    print("CALLS", json.dumps(dict(variant=name, round=n, calls=calls,
                                                  samples=sample["samples"])), flush=True)
                variants.reverse()
    finally:
        defaults.Child = child


if __name__ == "__main__":
    run()
