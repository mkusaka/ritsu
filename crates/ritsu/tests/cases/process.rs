// Compiled by tests/process.rs here and in ritsu-core-proto, with `ritsu` as a name for each.
use ritsu::{
    future::try_join,
    io::{AsyncRead, AsyncWrite, Transfer},
    process::{Child, Command, Overflow},
    signal::SignalKind,
    time::timeout,
    LocalExecutor, Runtime,
};
use rustix::process::{test_kill_process, Pid};
use std::{
    future::{poll_fn, Future},
    io,
    os::unix::process::ExitStatusExt,
    pin::pin,
    process::Stdio,
    sync::{RwLock, RwLockReadGuard},
    task::{Context, Poll, Waker},
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(60);
const LARGE: usize = 1 << 20;

// Every test that launches children shares this. Hold it exclusively if the
// readiness driver must be idle, or if closing a pipe must take effect at
// once. A child being launched holds copies of all descriptors until exec.
static DRIVER: RwLock<()> = RwLock::new(());
fn shared() -> RwLockReadGuard<'static, ()> {
    DRIVER.read().unwrap_or_else(|e| e.into_inner())
}
fn within<T>(future: impl Future<Output = T>) -> T {
    LocalExecutor::new()
        .run_until(timeout(LIMIT, future))
        .expect("the child made no progress")
}
fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}
fn pid(child: &Child) -> Pid {
    Pid::from_raw(child.id().unwrap() as i32).unwrap()
}
/// A zombie still exists, so this also waits until it was reaped.
fn until_reaped(pid: Pid) {
    let deadline = Instant::now() + LIMIT;
    while test_kill_process(pid).is_ok() {
        assert!(Instant::now() < deadline, "process {pid:?} was not reaped");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn output_separates_streams_and_keeps_the_status() {
    let _guard = shared();
    let output = within(
        shell("printf \"$WORD\"; printf err >&2; exit 3")
            .env("WORD", "out")
            .output(),
    )
    .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output.stdout, b"out");
    assert_eq!(output.stderr, b"err");
    // The default stdin is empty rather than inherited.
    let output = within(Command::new("cat").output()).unwrap();
    assert!(output.status.success() && output.stdout.is_empty());
}

#[test]
fn output_drains_both_pipes_beyond_their_capacity() {
    let _guard = shared();
    let script = format!("head -c {LARGE} /dev/zero >&2; head -c {LARGE} /dev/zero");
    let output = within(shell(&script).output()).unwrap();
    assert!(output.status.success());
    assert_eq!((output.stdout.len(), output.stderr.len()), (LARGE, LARGE));
}

#[test]
fn limited_output_keeps_a_prefix_and_lets_the_child_finish() {
    let _guard = shared();
    let script = format!("head -c {LARGE} /dev/zero; printf 12345 >&2; exit 3");
    let output = within(shell(&script).output_limited(5, Overflow::Discard)).unwrap();
    assert_eq!(output.stdout, [0; 5]);
    // Exactly the limit is not cut.
    assert_eq!(output.stderr, b"12345");
    assert!(output.stdout_cut && !output.stderr_cut);
    assert_eq!(output.status.code(), Some(3));
    let output = within(shell("printf x").output_limited(0, Overflow::Discard)).unwrap();
    assert!(output.stdout.is_empty() && output.stdout_cut && output.status.success());
}

#[test]
fn limited_output_kills_an_endless_writer() {
    let _guard = shared();
    // The silent stream stays open, so only the kill can end this.
    let output = within(shell("exec cat /dev/zero >&2").output_limited(100, Overflow::Kill));
    let output = output.unwrap();
    assert_eq!(output.stderr, [0; 100]);
    assert!(output.stderr_cut && !output.stdout_cut);
    assert_eq!(output.status.signal(), Some(9));
    // Without an overflow nothing is killed.
    let output = within(shell("printf ok").output_limited(2, Overflow::Kill)).unwrap();
    assert!(output.status.success() && !output.stdout_cut);
}

#[test]
fn a_large_round_trip_applies_backpressure_in_both_directions() {
    let _guard = shared();
    let mut child = Command::new("cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let input: Vec<u8> = (0..LARGE).map(|n| (n % 251) as u8).collect();
    let mut echoed = Vec::new();
    let write = async {
        stdin.write_all(&input).await?;
        drop(stdin);
        Ok::<_, io::Error>(())
    };
    let ((), count) = within(try_join(write, stdout.read_to_end(&mut echoed))).unwrap();
    assert_eq!(count, LARGE);
    assert!(echoed == input);
    assert!(within(child.wait()).unwrap().success());
}

#[test]
fn pipes_implement_the_byte_stream_traits() {
    async fn echo(sink: &mut impl AsyncWrite, source: &mut impl AsyncRead) -> [u8; 4] {
        assert_eq!(sink.write(b"ping").await.unwrap(), 4);
        let mut bytes = [0; 4];
        let mut filled = 0;
        while filled < bytes.len() {
            let count = source.read(&mut bytes[filled..]).await.unwrap();
            assert_ne!(count, 0);
            filled += count;
        }
        bytes
    }
    let _guard = shared();
    let mut child = Command::new("cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    assert_eq!(&within(echo(&mut stdin, &mut stdout)), b"ping");
    // A cancelled read consumes nothing. It runs in a runtime, because the pipe may not be watched
    // yet: a child that is fast has answered before each read so far.
    let mut byte = [0];
    let waits = within(poll_fn(|_| {
        let read = pin!(stdout.read(&mut byte));
        let seen = read.poll(&mut Context::from_waker(Waker::noop()));
        Poll::Ready(seen.is_pending())
    }));
    assert!(waits);
    assert_eq!(&within(echo(&mut stdin, &mut stdout)), b"ping");
    drop(stdin);
    assert_eq!(within(stdout.read(&mut byte)).unwrap(), 0);
    assert!(within(child.wait()).unwrap().success());
}

#[test]
fn writing_to_an_exited_child_is_a_broken_pipe() {
    let _guard = DRIVER.write().unwrap_or_else(|e| e.into_inner());
    let mut child = Command::new("true").stdin(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    within(child.wait()).unwrap();
    let error = within(stdin.write_all(b"late")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
}

/// Generic code ends the data like this. The child must see it.
#[test]
fn close_write_ends_the_input_of_a_child() {
    async fn send(sink: &mut impl AsyncWrite, bytes: &[u8]) -> io::Error {
        Transfer::new(bytes).write_all(sink).await.unwrap();
        sink.close_write().await.unwrap();
        // Another call has no effect.
        sink.close_write().await.unwrap();
        sink.write(b"late").await.unwrap_err()
    }
    // A launch elsewhere could hold a copy of the pipe.
    let _guard = DRIVER.write().unwrap_or_else(|e| e.into_inner());
    let mut child = Command::new("cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    // The handle stays, so only close_write can end the input.
    let late = within(send(&mut stdin, b"all of it"));
    assert_eq!(late.kind(), io::ErrorKind::BrokenPipe);
    let output = within(child.wait_with_output()).unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"all of it");
    let error = stdin.into_stdio().unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
}

#[test]
fn writes_after_closing_stdin_spend_budget() {
    let _guard = shared();
    let mut child = Command::new("true").stdin(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    within(stdin.close_write()).unwrap();
    within(child.wait()).unwrap();
    let mut writes = pin!(async {
        for _ in 0..=::ritsu::coop::DEFAULT_BUDGET {
            let error = stdin.write(b"late").await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        }
    });
    ::ritsu::internal::budget::scoped(|| {
        let mut cx = Context::from_waker(Waker::noop());
        assert!(writes.as_mut().poll(&mut cx).is_pending());
    });
    within(writes);
}

#[test]
fn children_form_a_pipeline_in_either_launch_order() {
    let _guard = shared();
    let produce = format!("head -c {LARGE} /dev/zero");
    // The consumer reads slowly enough to fill the pipe, which would break
    // a producer with a nonblocking descriptor.
    let consume = "sleep 0.1; wc -c";
    let count = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().parse::<usize>();

    let mut producer = shell(&produce).stdout(Stdio::piped()).spawn().unwrap();
    let input = producer.stdout.take().unwrap().into_stdio().unwrap();
    let output = within(shell(consume).stdin(input).output()).unwrap();
    assert_eq!(count(&output.stdout), Ok(LARGE));
    assert!(within(producer.wait()).unwrap().success());

    let mut consumer = shell(consume)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let sink = consumer.stdin.take().unwrap().into_stdio().unwrap();
    // The temporary command is dropped here, so the consumer sees EOF.
    let status = within(shell(&produce).stdout(sink).status()).unwrap();
    assert!(status.success());
    let output = within(consumer.wait_with_output()).unwrap();
    assert_eq!(count(&output.stdout), Ok(LARGE));
}

#[test]
fn a_cancelled_wait_can_be_repeated_until_killed() {
    let _guard = shared();
    let mut child = Command::new("sleep").arg("1000").spawn().unwrap();
    let process = pid(&child);
    for _ in 0..3 {
        assert!(LocalExecutor::new()
            .run_until(timeout(Duration::from_millis(5), child.wait()))
            .is_err());
        assert!(child.try_wait().unwrap().is_none());
    }
    child.start_kill().unwrap();
    let status = within(child.wait()).unwrap();
    assert_eq!(status.signal(), Some(9));
    assert!(test_kill_process(process).is_err());
    // The status is cached and the PID is never used again.
    assert_eq!(child.id(), None);
    assert_eq!(child.try_wait().unwrap(), Some(status));
    assert_eq!(within(child.wait()).unwrap(), status);
    child.start_kill().unwrap();
    within(child.kill()).unwrap();
}

#[test]
fn a_child_can_handle_a_termination_request() {
    let _guard = shared();
    let mut child = shell("trap 'exit 7' TERM; echo ready; while :; do sleep 0.05; done")
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut line = [0; 6];
    let stdout = child.stdout.as_mut().unwrap();
    assert_ne!(within(stdout.read(&mut line)).unwrap(), 0);
    for number in [0, -1, 100_000] {
        let error = child.send_signal(SignalKind::from_raw(number)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
    child.send_signal(SignalKind::TERMINATE).unwrap();
    assert_eq!(within(child.wait()).unwrap().code(), Some(7));
    // Nothing is sent to a PID that no longer belongs to the child.
    assert_eq!(child.id(), None);
    child.send_signal(SignalKind::TERMINATE).unwrap();
}

#[test]
fn wait_closes_stdin_and_status_ignores_output() {
    let _guard = shared();
    let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
    assert!(within(child.wait()).unwrap().success());
    // Without a reader the child fails instead of blocking.
    let status = within(
        Command::new("cat")
            .arg("/dev/zero")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .status(),
    )
    .unwrap();
    assert!(!status.success());
}

#[test]
fn many_exits_are_all_reported() {
    let _guard = shared();
    let runtime = Runtime::new(2, 64).unwrap();
    let mut group = runtime.group();
    for code in 0..24 {
        // Every child exits at about the same time, so signals coalesce.
        let mut child = shell(&format!("exit {code}")).spawn().unwrap();
        group
            .spawn(async move { (code, child.wait().await.unwrap().code()) })
            .unwrap();
    }
    for result in within(group.join_all()) {
        let (expected, code) = result.unwrap();
        assert_eq!(code, Some(expected));
    }
    runtime.shutdown();
}

#[test]
fn a_dropped_child_keeps_running_and_is_reaped() {
    let _guard = shared();
    let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
    let process = pid(&child);
    let stdin = child.stdin.take();
    drop(child);
    test_kill_process(process).unwrap();
    // A second orphan arrives while the reaper already waits.
    let finished = Command::new("true").spawn().unwrap();
    let second = pid(&finished);
    drop(finished);
    until_reaped(second);
    test_kill_process(process).unwrap();
    drop(stdin);
    until_reaped(process);
}

#[test]
fn many_dropped_children_are_all_reaped() {
    let _guard = shared();
    let mut inputs = Vec::new();
    let mut orphans = Vec::new();
    for _ in 0..32 {
        let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        inputs.push(child.stdin.take());
        orphans.push(child);
    }
    let processes: Vec<_> = orphans.iter().map(pid).collect();
    // Exits race with the handover to the reaper.
    let closing = thread::spawn(move || drop(inputs));
    drop(orphans);
    closing.join().unwrap();
    for process in processes {
        until_reaped(process);
    }
}

#[test]
fn kill_on_drop_covers_handles_and_cancelled_output() {
    let _guard = shared();
    let child = Command::new("sleep")
        .arg("1000")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let process = pid(&child);
    drop(child);
    until_reaped(process);

    let mut child = shell("echo ready; exec sleep 1000")
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let process = pid(&child);
    let mut line = [0; 6];
    let stdout = child.stdout.as_mut().unwrap();
    assert_ne!(within(stdout.read(&mut line)).unwrap(), 0);
    assert!(LocalExecutor::new()
        .run_until(timeout(Duration::from_millis(5), child.wait_with_output()))
        .is_err());
    until_reaped(process);
}

/// Start a group whose leader reports the PID of a grandchild that keeps
/// stdout open. The leader then runs `rest`.
fn family(rest: &str) -> (Child, Pid) {
    let mut child = shell(&format!("sleep 1000 & echo $!; {rest}"))
        .stdout(Stdio::piped())
        .new_process_group()
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let stdout = child.stdout.as_mut().unwrap();
    let mut line = Vec::new();
    while !line.ends_with(b"\n") {
        let mut byte = [0];
        assert_ne!(within(stdout.read(&mut byte)).unwrap(), 0);
        line.push(byte[0]);
    }
    let grandchild = String::from_utf8(line).unwrap().trim().parse().unwrap();
    (child, Pid::from_raw(grandchild).unwrap())
}

#[test]
fn dropping_a_group_leader_kills_its_descendants() {
    let _guard = shared();
    let (child, grandchild) = family("wait");
    let leader = pid(&child);
    test_kill_process(grandchild).unwrap();
    drop(child);
    until_reaped(leader);
    until_reaped(grandchild);

    // The leader is a zombie and the grandchild keeps the output open.
    let (child, grandchild) = family("exit 0");
    let leader = pid(&child);
    assert!(LocalExecutor::new()
        .run_until(timeout(Duration::from_millis(50), child.wait_with_output()))
        .is_err());
    until_reaped(leader);
    until_reaped(grandchild);
}

#[test]
fn an_overflow_kills_the_group() {
    let _guard = shared();
    let (child, grandchild) = family("exec cat /dev/zero");
    let output = within(child.wait_with_limited_output(8, Overflow::Kill)).unwrap();
    assert_eq!((output.stdout.len(), output.stdout_cut), (8, true));
    assert_eq!(output.status.signal(), Some(9));
    until_reaped(grandchild);
}

#[test]
fn a_group_is_signalled_only_until_its_leader_is_reaped() {
    let _guard = shared();
    // If the grandchild receives TERM first, `wait` can return and the
    // shell can exit normally before TERM reaches the leader.
    let (mut child, grandchild) = family("exec sleep 1000");
    child.signal_group(SignalKind::TERMINATE).unwrap();
    assert_eq!(within(child.wait()).unwrap().signal(), Some(15));
    until_reaped(grandchild);
    let error = child.signal_group(SignalKind::TERMINATE).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);

    // A leader that has exited alone is not an error before it is reaped.
    let mut child = Command::new("cat")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .new_process_group()
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    assert_eq!(within(stdout.read(&mut [0])).unwrap(), 0);
    child.signal_group(SignalKind::KILL).unwrap();
    within(child.wait()).unwrap();

    let mut child = Command::new("true").spawn().unwrap();
    let error = child.signal_group(SignalKind::KILL).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    within(child.wait()).unwrap();
}

#[test]
fn a_missing_program_is_an_error() {
    let _guard = shared();
    let mut command = Command::new("/nonexistent/ritsu");
    let error = command.spawn().err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert!(within(command.output()).is_err());
    assert!(within(command.status()).is_err());
}

#[test]
fn a_builder_launches_repeatedly_with_fresh_defaults() {
    let _guard = shared();
    let mut command = shell("cat; printf x");
    let (first, second) = (
        within(command.output()).unwrap(),
        within(command.output()).unwrap(),
    );
    assert_eq!(first.stdout, b"x");
    assert_eq!(second.stdout, b"x");
    // Capturing did not turn pipes on for a plain launch.
    let mut child = command.stdin(Stdio::null()).spawn().unwrap();
    assert!(child.stdout.is_none() && child.stderr.is_none());
    within(child.wait()).unwrap();
}
