"""Count wake calls during external submission in a disposable Linux build."""
from pathlib import Path
import subprocess
import sys
import tempfile


def inject(path, needle, replacement):
    data = path.read_text()
    if data.count(needle) != 1:
        raise ValueError(f"review probe at {path}: {needle}")
    path.write_text(data.replace(needle, replacement))


def run(root):
    src = root / "crates/ritsu/src"
    with (src / "lib.rs").open("a") as lib:
        lib.write("""
std::thread_local! {
    pub static CALLS: std::cell::Cell<[u64; 3]> = const { std::cell::Cell::new([0; 3]) };
}
pub(crate) fn record_wake(index: usize) {
    CALLS.with(|cell| {
        let mut calls = cell.get();
        calls[index] += 1;
        cell.set(calls);
    });
}
""")
    for i, (variant, receiver) in enumerate([("Thread", "thread"), ("Driver", "parker")]):
        call = f"{receiver}.unpark()"
        inject(src / "runtime/sleeper.rs", f"Self::{variant}({receiver}) => {call},",
               f"Self::{variant}({receiver}) => {{ crate::record_wake({i}); {call} }},")
    inject(src / "io/worker.rs", "if self.token.notify() {",
           "if self.token.notify() { crate::record_wake(2);")
    bench = root / "perf/src/bin/batch_scale.rs"
    inject(bench, '["mutex-thread", "mutex-worker", "tokio"]',
           '["mutex-thread", "mutex-worker"]')
    inject(bench, "let mut submit = 0;", "let mut submit = [0u64; 3];")
    inject(bench, "-> (u128, u128)", "-> ([u64; 3], u128)")
    inject(bench, "let start = Instant::now();",
           "ritsu::CALLS.with(|c| c.set([0; 3])); let start = Instant::now();")
    inject(bench, "let launch = start.elapsed().as_nanos();",
           "let launch = ritsu::CALLS.with(|c| c.get());")
    inject(bench, "submit += launch;", "for i in 0..3 { submit[i] += launch[i]; }")
    inject(bench, "submit_ns,total_ns", "thread_calls,driver_calls,parked_claims")
    inject(bench, "let (submit, total) = if", "let (submit, _) = if")
    inject(bench, '{submit},{total}");', '{},{},{}", submit[0], submit[1], submit[2]);')
    subprocess.run(["cargo", "+stable", "run", "--locked", "--release",
                    "--manifest-path", "perf/Cargo.toml", "--bin", "batch_scale"],
                   cwd=root, check=True)


if __name__ == "__main__":
    if sys.platform != "linux":
        raise SystemExit("The comparison uses the Linux driver")
    with tempfile.TemporaryDirectory() as folder:
        repo = Path(__file__).resolve().parents[1]
        snapshot = Path(folder) / "snapshot.tar"
        subprocess.run(["git", "archive", "-o", str(snapshot), "HEAD"], cwd=repo, check=True)
        subprocess.run(["tar", "-xf", str(snapshot)], cwd=folder, check=True)
        run(Path(folder))
