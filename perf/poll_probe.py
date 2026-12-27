"""Count busy worker waits without ptrace on disposable copies of HEAD."""
from pathlib import Path
import subprocess
import tempfile

import defaults
import poll_intervals

COUNTERS = ("polls", "empty", "events", "full", "sleeps")


def edit(root, path, marker, replacement):
    file = root / path
    source = file.read_text()
    if source.count(marker) != 1:
        raise ValueError(f"review {path} before probing")
    file.write_text(source.replace(marker, replacement))


def instrument(root):
    with (root / "crates/ritsu/src/lib.rs").open("a") as lib:
        lib.write("""
#[doc(hidden)]
pub static POLL_PROBE: [std::sync::atomic::AtomicU64; 5] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 5];
""")
    edit(root, "crates/ritsu/src/io/worker.rs", "queue.dispatch(&mut self.events);", """
                use std::sync::atomic::Ordering::Relaxed;
                let probe = &crate::POLL_PROBE;
                if sleep {
                    probe[4].fetch_add(1, Relaxed);
                } else {
                    probe[0].fetch_add(1, Relaxed);
                    let n = self.events.len();
                    if n == 0 {
                        probe[1].fetch_add(1, Relaxed);
                    } else {
                        probe[2].fetch_add(n as u64, Relaxed);
                        if n == self.events.capacity() {
                            probe[3].fetch_add(1, Relaxed);
                        }
                    }
                }
                queue.dispatch(&mut self.events);""")
    edit(root, "perf/src/bin/defaults_server.rs",
         'println!("{} {}", counters(), lateness(&late))',
         '''println!("{} {} {}", counters(), lateness(&late),
             ritsu::POLL_PROBE.iter().map(|v| v.load(std::sync::atomic::Ordering::Relaxed)
             .to_string()).collect::<Vec<_>>().join(" "))''')


decode = defaults.decode


def measured(first, last, *args):
    size = len(COUNTERS)
    row = decode(first[:-size], last[:-size], *args)
    for name, a, b in zip(COUNTERS, first[-size:], last[-size:]):
        row[name] = int(b) - int(a)
    return row


if __name__ == "__main__":
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        archive = root / "src.tar"
        subprocess.run(["git", "archive", "-o", str(archive), "HEAD"], cwd=repo, check=True)
        subprocess.run(["tar", "-xf", str(archive)], cwd=root, check=True)
        instrument(root)
        defaults.decode = measured
        defaults.GROUPS["throughput"] = [
            c for c in defaults.GROUPS["throughput"]
            if c["load"] == "closed" and c["payload"] == 64 and c["conns"] == 1000
        ]
        if len(defaults.GROUPS["throughput"]) != 1:
            raise RuntimeError("review throughput scenarios")
        poll_intervals.run(root)
