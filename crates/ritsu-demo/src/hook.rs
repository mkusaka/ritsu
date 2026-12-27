//! Runs the configured command for each stored paste.
use crate::{log, metrics::Guard, server::App};
use ritsu::{
    channel,
    process::{Command, Overflow},
    sync::{CancellationToken, WaitGuard},
    time::timeout,
};
use std::{io, path::PathBuf, process::Stdio, sync::Arc};

/// Bytes of the error output that a log line may contain.
const COMPLAINT: usize = 512;

/// One command to run.
pub struct Job {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    /// The request that stored the paste.
    pub request: String,
    /// Lets the shutdown wait for accepted jobs.
    pub pending: WaitGuard,
}

/// Run queued jobs one after the other until the queue is closed and empty,
/// or until the token is cancelled.
pub async fn work(app: Arc<App>, queue: channel::Receiver<Job>, stop: CancellationToken) {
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
        .kill_on_drop(true)
        // The timeout then also kills what the command started, and Ctrl-C on
        // a terminal does not reach it before the drain.
        .new_process_group();
    // Ends when the command and everyone who shares its stderr has finished.
    let run = command.output_limited(COMPLAINT, Overflow::Discard);
    let outcome = timeout(app.config.hook_timeout, run).await;
    let complaint = match &outcome {
        Ok(Ok(output)) => String::from_utf8_lossy(&output.stderr),
        _ => "".into(),
    };
    let (counter, outcome): (_, &dyn std::fmt::Display) = match &outcome {
        Ok(Ok(output)) if output.status.success() => (&app.metrics.hooks_ok, &output.status),
        Ok(Ok(output)) => (&app.metrics.hooks_failed, &output.status),
        Ok(Err(error)) => (&app.metrics.hooks_failed, error),
        Err(_) => (&app.metrics.hooks_killed, &"killed after the timeout"),
    };
    counter.add(1);
    log::event(
        "info",
        "hook",
        &[
            ("paste", &job.name),
            ("outcome", outcome),
            ("stderr", &complaint.trim_end()),
        ],
    );
}

/// An absolute path for the data directory, since the command should not
/// depend on a working directory.
pub fn absolute(path: &std::path::Path) -> io::Result<PathBuf> {
    std::path::absolute(path)
}
