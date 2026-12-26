"""Sample the Linux HTTP load example and verify its terminal report."""
from pathlib import Path
import argparse
import re
import subprocess
import sys
import time


def run(program, requests, clients):
    start = time.monotonic()
    with subprocess.Popen([program, str(requests), str(clients)], stdout=subprocess.PIPE, text=True) as child:
        root = Path(f"/proc/{child.pid}")
        print("elapsed_s,rss_kib,fds,threads", flush=True)
        try:
            while child.poll() is None:
                elapsed = time.monotonic() - start
                if elapsed > 320:
                    raise TimeoutError("client deadline exceeded")
                try:
                    status = root.joinpath("status").read_text()
                    rss = re.search(r"VmRSS:\s+(\d+) kB", status)
                    if rss:
                        fds = len(list(root.joinpath("fd").iterdir()))
                        threads = len(list(root.joinpath("task").iterdir()))
                        print(f"{elapsed:.3f},{rss[1]},{fds},{threads}", flush=True)
                except FileNotFoundError:
                    if child.poll() is None:
                        raise
                time.sleep(1)
        finally:
            if child.poll() is None:
                child.kill()
        output = child.stdout.read()
        print(output, end="", file=sys.stderr)
        if (child.returncode != 0 or f"Verified {requests} responses in " not in output
                or "accept_errors: 0, failed: 0, aborted: 0" not in output):
            raise RuntimeError("HTTP workload did not finish cleanly")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("program")
    parser.add_argument("--requests", type=int, default=6_000_000)
    parser.add_argument("--clients", type=int, default=16)
    args = parser.parse_args()
    if args.requests < 1 or not 1 <= args.clients <= 512:
        parser.error("expected positive requests and 1..512 clients")
    run(args.program, args.requests, args.clients)
