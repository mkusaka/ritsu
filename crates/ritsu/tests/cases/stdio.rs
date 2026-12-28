// Compiled by tests/stdio.rs here and tests/threads.rs in ritsu-core-proto, with `ritsu` as a name
// for each.
use ritsu::{
    stdio::{stderr, stdin, stdout},
    time::timeout,
    LocalExecutor, Runtime,
};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{exit, Child, Command, Stdio},
    thread,
    time::Duration,
};

const ROLE: &str = "RITSU_STDIO_ROLE";
const LIMIT: Duration = Duration::from_secs(60);

/// A child being launched by another test thread briefly holds a copy of
/// every descriptor, and macOS cannot create close-on-exec pipes atomically.
/// Hold this to launch, or to close the last reader of a pipe for certain.
fn exclude_launches() -> std::sync::MutexGuard<'static, ()> {
    static LAUNCH: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LAUNCH.lock().unwrap_or_else(|error| error.into_inner())
}

fn start(role: &str) -> Child {
    let _launch = exclude_launches();
    // The name of the test without the name of the crate.
    let name = concat!(module_path!(), "::role").split_once("::").unwrap().1;
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(ROLE, role)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// Entry point of the children. Does nothing in a normal test run.
#[test]
fn role() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    // Bound every blocking read and wait of the parent.
    thread::spawn(|| {
        thread::sleep(LIMIT);
        std::process::abort();
    });
    let ex = LocalExecutor::new();
    match role.as_str() {
        "echo" => ex.run_until(async {
            let mut bytes = vec![0; 5000];
            loop {
                let count = stdin().read(&mut bytes).await.unwrap();
                if count == 0 {
                    break;
                }
                // The test harness prints to stdout, so check bytes here.
                stderr().write_all(&bytes[..count]).await.unwrap();
            }
            stdout().write_all(b"\nfinished\n").await.unwrap();
        }),
        "cancel" => ex.run_until(async {
            let mut bytes = [0; 16];
            assert!(timeout(Duration::from_millis(5), stdin().read(&mut bytes))
                .await
                .is_err());
            stderr().write_all(b"cancelled\n").await.unwrap();
            let count = stdin().read(&mut bytes).await.unwrap();
            stderr().write_all(&bytes[..count]).await.unwrap();
        }),
        "pending" => {
            let runtime = Runtime::new(1, 4).unwrap();
            let (polled, started) = std::sync::mpsc::channel();
            let task = runtime.spawn(async move {
                polled.send(()).unwrap();
                stdin().read(&mut [0; 16]).await
            });
            started.recv().unwrap();
            runtime.shutdown();
            assert!(ex.run_until(task.unwrap()).is_err());
            ex.run_until(stderr().write_all(b"stopped\n")).unwrap();
        }
        "broken" => ex.run_until(async {
            // The harness has printed its header. Stdout can close now.
            stderr().write_all(b"ready\n").await.unwrap();
            let mut byte = [0];
            stdin().read(&mut byte).await.unwrap();
            let error = stdout().write_all(b"nobody reads\n").await.unwrap_err();
            let text = format!("{:?}\n", error.kind());
            stderr().write_all(text.as_bytes()).await.unwrap();
        }),
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        "full" => {
            use rustix::{
                fs::{fcntl_getfl, fcntl_setfl, OFlags},
                io::{write, Errno},
            };
            // Stays in the buffer of std until the next write flushes it.
            print!("P");
            let raw = std::io::stdout();
            let flags = fcntl_getfl(&raw).unwrap();
            fcntl_setfl(&raw, flags | OFlags::NONBLOCK).unwrap();
            for size in [4096, 1] {
                while write(&raw, &vec![b'z'; size]) != Err(Errno::AGAIN) {}
            }
            ex.run_until(async {
                let mut output = stdout();
                let mut pending = std::pin::pin!(output.write_all(b"A1"));
                assert!(timeout(Duration::from_millis(50), pending.as_mut())
                    .await
                    .is_err());
                stderr().write_all(b"full\n").await.unwrap();
                pending.await.unwrap();
            });
        }
        other => panic!("unknown role {other}"),
    }
    // Leave at once. A completed write must already be visible.
    exit(0);
}

#[test]
fn input_reaches_output_unchanged() {
    let mut child = start("echo");
    let input: Vec<u8> = (0..300_000).map(|n| (n % 251) as u8).collect();
    let mut stdin = child.stdin.take().unwrap();
    let sent = input.clone();
    let writer = thread::spawn(move || stdin.write_all(&sent).unwrap());
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(output.status.success());
    assert!(output.stderr == input);
    assert!(output.stdout.ends_with(b"\nfinished\n"));
}

#[test]
fn a_cancelled_read_does_not_lose_input() {
    let mut child = start("cancel");
    let mut lines = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    lines.read_line(&mut line).unwrap();
    assert_eq!(line, "cancelled\n");
    child.stdin.take().unwrap().write_all(b"kept").unwrap();
    line.clear();
    lines.read_to_string(&mut line).unwrap();
    assert_eq!(line, "kept");
    assert!(child.wait().unwrap().success());
}

#[test]
fn a_pending_read_blocks_neither_shutdown_nor_exit() {
    let mut child = start("pending");
    // Keep stdin open and silent until the child is gone.
    let stdin = child.stdin.take();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stderr, b"stopped\n");
    drop(stdin);
}

#[cfg(unix)]
#[test]
fn a_closed_output_is_an_error() {
    let mut child = start("broken");
    let mut lines = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    lines.read_line(&mut line).unwrap();
    assert_eq!(line, "ready\n");
    {
        let _launch = exclude_launches();
        drop(child.stdout.take());
    }
    child.stdin.take().unwrap().write_all(b"x").unwrap();
    line.clear();
    lines.read_to_string(&mut line).unwrap();
    assert_eq!(line, "BrokenPipe\n");
    assert!(child.wait().unwrap().success());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_full_nonblocking_output_is_waited_for_and_never_duplicated() {
    let mut child = start("full");
    let mut lines = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    lines.read_line(&mut line).unwrap();
    assert_eq!(line, "full\n");
    let mut output = Vec::new();
    let mut stdout = child.stdout.take().unwrap();
    stdout.read_to_end(&mut output).unwrap();
    assert!(output.ends_with(b"zzPA1"));
    assert!(child.wait().unwrap().success());
}
