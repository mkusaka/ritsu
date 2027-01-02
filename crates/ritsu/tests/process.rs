#![cfg(all(any(target_os = "linux", target_os = "macos"), feature = "process"))]
include!("cases/process.rs");
use ritsu::future::join;

#[test]
fn finished_children_release_their_piped_input() {
    let _guard = DRIVER.write().unwrap_or_else(|e| e.into_inner());
    let mut first = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
    let mut second = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
    let (a, b) = within(join(first.wait(), second.wait()));
    assert!(a.unwrap().success() && b.unwrap().success());
    assert!(first.stdin.is_none() && second.stdin.is_none());
    drop((first, second));
}
