//! Runtimes shared by the binaries that compare candidate defaults.
//!
//! A label is `tokio` or a Ritsu backend, `mutex`, `atomic-slots` or
//! `embedded`. The suffix `-thread` or `-worker` selects the I/O driver.
//! Without it the runtime keeps its default.
#![allow(dead_code)]
use ritsu::{io::IoDriver, runtime::ExperimentalBackend as Backend};

/// Start the Ritsu runtime of a label. The Tokio label has no such runtime.
pub fn ritsu_runtime(
    label: &str,
    workers: usize,
    capacity: usize,
    stealing: bool,
) -> ritsu::Runtime {
    let (backend, driver) = if let Some(backend) = label.strip_suffix("-thread") {
        (backend, Some(IoDriver::ReactorThread))
    } else if let Some(backend) = label.strip_suffix("-worker") {
        (backend, Some(IoDriver::Worker))
    } else {
        (label, None)
    };
    let mut builder = ritsu::Runtime::builder()
        .workers(workers)
        .capacity(capacity)
        .work_stealing(stealing)
        .experimental_backend(match backend {
            "mutex" => Backend::Mutex,
            "atomic-slots" => Backend::AtomicSlots,
            "embedded" => Backend::Embedded,
            _ => panic!("unknown backend {backend}"),
        });
    if let Some(driver) = driver {
        builder = builder.io_driver(driver);
    }
    let runtime = builder.build().unwrap();
    // Never label a fallback as the worker driver.
    let polling = driver.unwrap_or_default() == IoDriver::Worker;
    assert_eq!(runtime.polling_workers(), if polling { workers } else { 0 });
    runtime
}

pub fn tokio_runtime(workers: usize) -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()
        .unwrap()
}
