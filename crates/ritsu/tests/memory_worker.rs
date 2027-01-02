//! The shared allocator follows a real runtime worker, not only scripted polls.
#![cfg(not(miri))]
use scopebudget::{
    heap::{Allocator, Heap, Limits},
    Level, Scope, Verdict,
};

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

#[test]
fn runtime_worker_has_its_own_measurement_context() {
    let runtime = ritsu::Runtime::new(2, 8).unwrap();
    let scope = std::sync::Arc::new(Heap::checked(Limits::NO_ALLOC));
    let child = scope.clone();
    let worker = runtime
        .spawner()
        .spawn_on(1, async move {
            child
                .poll(async {
                    (
                        std::thread::current().id(),
                        std::hint::black_box(Box::new([0u8; 32])),
                    )
                })
                .await
        })
        .unwrap();
    let (worker_id, block) = runtime.block_on(worker).unwrap();
    assert_ne!(worker_id, std::thread::current().id());
    assert_eq!(scope.counts().live, 32);
    drop(block);
    assert_eq!(scope.counts().live, 0);
    assert_eq!(
        scope.check(Scope::new("allocation on runtime worker", Level::Allow)),
        Verdict::Over
    );
}
