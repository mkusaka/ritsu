// On Linux, optionally bind each worker before the start barriers.
// A process-wide taskset mask still permits both peers to share a CPU.
pub fn bind_worker(variable: &str, index: usize) {
    let Ok(list) = std::env::var(variable) else {
        return;
    };
    let cpus: Vec<_> = list.split(',').collect();
    let cpu = cpus[index % cpus.len()];
    let status = || -> std::io::Result<bool> {
        let tid = std::fs::read_link("/proc/thread-self")?;
        let Some(tid) = tid.file_name() else {
            return Ok(false);
        };
        if cpu.parse::<usize>().is_err() {
            return Ok(false);
        }
        Ok(std::process::Command::new("taskset")
            .args(["-pc", cpu])
            .arg(tid)
            .stdout(std::process::Stdio::null())
            .status()?
            .success())
    };
    if !matches!(status(), Ok(true)) {
        // The rest of the team may already be blocked on the barrier.
        eprintln!("Could not bind worker {index} to CPU {cpu}. Check Linux procfs, taskset and the allowed CPU list.");
        std::process::exit(2);
    }
}
