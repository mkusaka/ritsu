//! Runs the configured command for each stored paste.
use crate::{log, server::App, tracked::Guard};
use ritsu::{
    channel::mpmc,
    io::timeout,
    process::Command,
    sync::{CancellationToken, Worker},
};
use std::{io, os::unix::process::CommandExt, path::PathBuf, process::Stdio, sync::Arc};

/// One command to run.
pub struct Job {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    /// The request that stored the paste.
    pub request: String,
    /// Lets the shutdown wait for accepted jobs.
    pub pending: Worker,
}

/// Run queued jobs one after the other until the queue is closed and empty,
/// or until the token is cancelled.
pub async fn work(app: Arc<App>, queue: mpmc::Receiver<Job>, stop: CancellationToken) {
    loop {
        let job = ritsu::select! {
            () = stop.cancelled() => return,
            job = queue.recv() => match job {
                Ok(job) => job,
                Err(_) => return,
            },
        };
        // A new task does not inherit the id, and this one serves many.
        let id = job.request.clone();
        log::REQUEST.scope(id, run(&app, job)).await;
    }
}

async fn run(app: &App, job: Job) {
    let Some((program, args)) = &app.config.hook else {
        return;
    };
    let _running = Guard::new(&app.metrics.hooks);
    // Arguments go to the program as they are. There is no shell, and a valid
    // name cannot look like an option because an absolute path precedes it.
    let mut command = Command::new(program);
    command
        .args(args)
        .arg(&job.path)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("PASTE_NAME", &job.name)
        .env("PASTE_SIZE", job.size.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // Ctrl-C on a terminal reaches the whole foreground group.
    command.as_std_mut().process_group(0);
    let outcome = timeout(app.config.hook_timeout, command.status()).await;
    let (counter, outcome): (_, &dyn std::fmt::Display) = match &outcome {
        Ok(Ok(status)) if status.success() => (&app.metrics.hooks_ok, status),
        Ok(Ok(status)) => (&app.metrics.hooks_failed, status),
        Ok(Err(error)) => (&app.metrics.hooks_failed, error),
        Err(_) => (&app.metrics.hooks_killed, &"killed after the timeout"),
    };
    counter.add(1);
    log::event(
        "info",
        "hook",
        &[("paste", &job.name), ("outcome", outcome)],
    );
}

/// An absolute path for the data directory, since the command should not
/// depend on a working directory.
pub fn absolute(path: &std::path::Path) -> io::Result<PathBuf> {
    std::path::absolute(path)
}
