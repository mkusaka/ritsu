//! Forward the output of a child line by line until it exits or the user
//! presses Ctrl-C. Run a command of your own by passing it as arguments (Unix only).
#[cfg(unix)]
use ritsu::{
    future::race,
    internal::{shutdown_idle_reactor, shutdown_idle_timer},
    process::{Child, Command},
    signal::shutdown,
    stdio::stdout,
    time::timeout,
    LocalExecutor,
};
#[cfg(unix)]
use std::{io, process::Stdio, time::Duration};

#[cfg(unix)]
enum Event {
    Exited,
    Stop(&'static str),
}

#[cfg(unix)]
async fn forward(child: &mut Child) -> io::Result<Event> {
    let Some(mut output) = child.stdout.take() else {
        return Err(io::ErrorKind::NotFound.into());
    };
    let mut bytes = vec![0; 4096];
    loop {
        match output.read(&mut bytes).await? {
            0 => return Ok(Event::Exited),
            count => stdout().write_all(&bytes[..count]).await?,
        }
    }
}

#[cfg(unix)]
async fn supervise() -> io::Result<()> {
    // Listen before the child exists, so no request is missed.
    let stop = shutdown();
    let mut args = std::env::args_os().skip(1);
    let mut command = match args.next() {
        Some(program) => Command::new(program),
        None => {
            let mut demo = Command::new("sh");
            demo.args(["-c", "for n in 1 2 3; do echo line $n; sleep 0.1; done"]);
            demo
        }
    };
    let mut child = command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let stop = async {
        stop.await?;
        Ok(Event::Stop("Stopping the child\n"))
    };
    if let Event::Stop(message) = race(stop, forward(&mut child)).await? {
        stdout().write_all(message.as_bytes()).await?;
        child.start_kill()?;
    }
    let status = timeout(Duration::from_secs(5), child.wait())
        .await
        .map_err(|_| io::ErrorKind::TimedOut)??;
    let summary = format!("Child finished with {status}\n");
    stdout().write_all(summary.as_bytes()).await
}

#[cfg(unix)]
fn main() -> io::Result<()> {
    LocalExecutor::new().run_until(supervise())?;
    shutdown_idle_timer()?;
    shutdown_idle_reactor()?;
    Ok(())
}

#[cfg(not(unix))]
fn main() -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "the supervise example requires Unix process and signal support",
    ))
}
