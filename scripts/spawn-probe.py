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


def vary_spin(root):
    """Compare existing idle probing budgets without changing installed defaults."""
    src = root / "crates/ritsu/src"
    with (src / "lib.rs").open("a") as lib:
        lib.write("""
pub static SPIN: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
""")
    runtime = src / "runtime.rs"
    inject(runtime, "executor.run_until(poll_fn(|cx| {",
           "executor.run_until_with_spin_budget(poll_fn(|cx| {")
    inject(runtime, "    }));\n}\n\n/// A fixed set of worker threads.",
           "    }), crate::SPIN.load(std::sync::atomic::Ordering::Relaxed));\n}\n\n"
           "/// A fixed set of worker threads.")
    executor = src / "executor.rs"
    inject(executor, "let mut checked = false;", """
        let burst_only = budget == 129;
        let budget = if burst_only { 128 } else { budget };
        let mut checked = false;""")
    inject(executor, "if budget > 0 && !checked {", """
                    let busy = BURST.with(|count| count.replace(0) >= 2);
                    if budget > 0 && !checked && (!burst_only || busy) {""")
    inject(executor, "match next {", """
            BURST.with(|count| count.set(count.get().saturating_add(1)));
            match next {""")
    with executor.open("a") as f:
        f.write("""
std::thread_local! {
    static BURST: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}
""")
    bench = root / "perf/src/bin/batch_scale.rs"
    inject(bench, '["mutex-thread", "mutex-worker", "tokio"]',
           '["mutex-thread", "mutex-worker", "burst", "spin128"]')
    inject(bench, "0..9", "0..10")
    inject(bench, "let rt = support::ritsu_runtime(label, 2, 1024, false);", """
                    let budget = if label == "burst" { 129 } else { label.strip_prefix("spin").map_or(0, |s| s.parse().unwrap()) };
                    ritsu::SPIN.store(budget, std::sync::atomic::Ordering::Relaxed);
                    let mode = if budget == 0 { label } else { "mutex-worker" };
                    let rt = support::ritsu_runtime(mode, 2, 1024, false);""")


def measure_wakes(root):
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
    inject(src / "io/worker.rs", "if self.token.notify() && !self.plain.wake() {",
           "if self.token.notify() && { crate::record_wake(2, 0); !self.plain.wake() } {")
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


def measure_cpu(root):
    """One process per cell. Charge startup, warmup and teardown to CPU time."""
    import resource

    vary_spin(root)
    bench = root / "perf/src/bin/batch_scale.rs"
    inject(bench, "for round in 0..10 {", """
    let args: Vec<_> = std::env::args().collect();
    for round in 0..10 {
        if round != args[1].parse::<usize>().unwrap() { continue; }""")
    inject(bench, "for batch in sizes {", """
            for batch in sizes {
                if batch != args[2].parse::<usize>().unwrap() { continue; }""")
    inject(bench, "for label in labels {", """
                for label in labels {
                    if label != args[3] { continue; }""")
    inject(bench, "async fn ready(id: usize) -> usize {\n    black_box(id)\n}", """
fn ready(id: usize) -> impl Future<Output = usize> {
    let capture = black_box([id as u8; 4096]);
    async move {
        black_box(&capture);
        black_box(id)
    }
}""")
    subprocess.run(["cargo", "+stable", "build", "--locked", "--release",
                    "--manifest-path", "perf/Cargo.toml", "--bin", "batch_scale",
                    "--target-dir", "cpu-target"], cwd=root, check=True)
    binary = root / "cpu-target/release/batch_scale"
    labels = ["mutex-thread", "mutex-worker", "burst", "spin128"]
    print("variant,round,batch,tasks,submit_ns,total_ns,process_cpu_ns")
    for n in range(8):
        for batch in ([1, 256] if n % 2 == 0 else [256, 1]):
            for label in labels:
                before = resource.getrusage(resource.RUSAGE_CHILDREN)
                data = subprocess.check_output([binary, str(n), str(batch), label], text=True)
                after = resource.getrusage(resource.RUSAGE_CHILDREN)
                cpu = (after.ru_utime - before.ru_utime) + (after.ru_stime - before.ru_stime)
                _, row = data.splitlines()
                assert row.startswith(f"{label},{n},{batch},")
                print(f"{row},{round(cpu * 1e9)}", flush=True)
        labels.append(labels.pop(0))


def run(root):
    if sys.argv[1:] == ["--cpu"]:
        return measure_cpu(root)
    if sys.argv[1:] == ["--spin"]:
        vary_spin(root)
    elif not sys.argv[1:]:
        measure_wakes(root)
    else:
        raise SystemExit("usage: spawn-probe.py [--spin|--cpu]")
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
