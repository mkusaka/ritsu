//! Expansion through the public re-exports.
use std::{cell::Cell, io, rc::Rc, time::Duration};

#[ritsu::test]
async fn local_values_and_explicit_return() {
    let value = Rc::new(Cell::new(1));
    let copy = value.clone();
    ritsu::coop::yield_now().await;
    copy.set(2);
    if value.get() == 2 {
        return;
    }
    panic!("the task resumed with another value");
}

#[ritsu::test(timeout_ms = 30_000)]
async fn question_mark_uses_the_declared_error() -> Result<(), Box<dyn std::error::Error>> {
    let number: i32 = "42".parse()?;
    assert_eq!(number, 42);
    ritsu::time::sleep(Duration::from_millis(1)).await;
    Err::<(), _>(io::Error::other("ignored")).or(Ok(()))
}

#[ritsu::test(timeout_ms = 20)]
#[should_panic(expected = "test timed out")]
async fn expiry_fails_the_test() {
    std::future::pending::<()>().await;
}

/// Attributes and visibility stay on the generated function.
#[ritsu::main]
#[must_use]
pub async fn entry() -> io::Result<u8> {
    ritsu::coop::yield_now().await;
    Ok(7)
}

#[ritsu::main(workers = 2)]
async fn parallel() -> usize {
    // The root future may hold non-Send values.
    let total = Rc::new(Cell::new(0));
    let runtime = ritsu::runtime::Spawner::current().unwrap();
    for value in 1..=2 {
        let task = runtime.spawn(async move { value });
        total.set(total.get() + task.unwrap().await.unwrap());
    }
    // The macro must pass exactly two workers to the builder (1024 slots each).
    let _held: Vec<_> = (0..2 * 1024)
        .map(|_| runtime.spawn(std::future::pending::<()>()).unwrap())
        .collect();
    assert!(runtime.spawn(async {}).unwrap_err().is_full());
    total.get()
}

#[test]
fn main_with_workers_runs_inside_a_runtime() {
    assert_eq!(parallel(), 3);
    assert!(ritsu::runtime::Spawner::current().is_err());
}

#[test]
fn main_returns_the_output_and_can_run_again() {
    assert_eq!(entry().unwrap(), 7);
    assert_eq!(entry().unwrap(), 7);
}
