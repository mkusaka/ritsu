#![cfg(all(any(target_os = "linux", target_os = "macos"), feature = "process"))]
include!("cases/process.rs");
use ritsu::future::join;

// The new core has no such thread, so this stays here.
#[test]
fn finished_children_let_the_reactor_stop() {
    let _guard = DRIVER.write().unwrap_or_else(|e| e.into_inner());
    let mut first = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
    let mut second = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
    let (a, b) = within(join(first.wait(), second.wait()));
    assert!(a.unwrap().success() && b.unwrap().success());
    // The handles still exist but hold no descriptor.
    drop((first, second));
}
