//! Runtimes shared by comparison binaries.
#![allow(dead_code)]

pub fn ritsu_runtime(label: &str, workers: usize, capacity: usize) -> ritsu::Runtime {
    assert_eq!(label, "ritsu");
    ritsu::Runtime::new(workers, capacity).unwrap()
}

pub fn tokio_runtime(workers: usize) -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()
        .unwrap()
}
