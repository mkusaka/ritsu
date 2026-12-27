"""Count and time wake calls during external submission in a disposable Linux build."""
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
    pub static CALLS: std::cell::Cell<[u64; 5]> = const { std::cell::Cell::new([0; 5]) };
}
pub(crate) fn record_wake(index: usize, nanos: u64) {
    CALLS.with(|cell| {
        let mut calls = cell.get();
        calls[index] += 1;
        calls[3] += nanos;
        cell.set(calls);
    });
}
""")
    inject(src / "executor.rs", "return parker.unpark();",
           "let start = std::time::Instant::now(); parker.unpark(); crate::record_wake(1, start.elapsed().as_nanos() as u64); return;")
    inject(src / "executor.rs", "self.available.notify_one();",
           "let start = std::time::Instant::now(); self.available.notify_one(); crate::record_wake(0, start.elapsed().as_nanos() as u64);")
    inject(src / "io/worker.rs", "if self.token.notify() {",
           "if self.token.notify() { crate::record_wake(2, 0);")
    bench = root / "perf/src/bin/batch_scale.rs"
    inject(bench, '["mutex-thread", "mutex-worker", "tokio"]',
           '["mutex-thread", "mutex-worker"]')
    inject(bench, "let mut submit = 0;", "let mut submit = [0u64; 5];")
    inject(bench, "-> (u128, u128)", "-> ([u64; 5], u128)")
    inject(bench, "let start = Instant::now();",
           "ritsu::CALLS.with(|c| c.set([0; 5])); let start = Instant::now();")
    inject(bench, "let launch = start.elapsed().as_nanos();",
           "let mut launch = ritsu::CALLS.with(|c| c.get()); launch[4] = start.elapsed().as_nanos() as u64;")
    inject(bench, "submit += launch;", "for i in 0..5 { submit[i] += launch[i]; }")
    inject(bench, "submit_ns,total_ns", "condvar_calls,driver_calls,parked_claims,notify_ns,submit_ns")
    inject(bench, "let (submit, total) = if", "let (submit, _) = if")
    inject(bench, '{submit},{total}");', '{},{},{},{},{}", submit[0], submit[1], submit[2], submit[3], submit[4]);')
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
