//! Variants shared by the binaries that compare candidate defaults.
#![allow(dead_code)]
use ritsu::{io::IoDriver, runtime::ExperimentalBackend as Backend};

pub const LABELS: [&str; 5] = [
    "mutex-thread",
    "mutex-worker",
    "embedded-thread",
    "embedded-worker",
    "tokio",
];

/// Start the Ritsu runtime of a label. The Tokio label has no such runtime.
pub fn ritsu_runtime(
    label: &str,
    workers: usize,
    capacity: usize,
    stealing: bool,
    embedded: Option<usize>,
) -> ritsu::Runtime {
    let (backend, driver) = label.split_once('-').expect("not a Ritsu label");
    let mut builder = ritsu::Runtime::builder()
        .workers(workers)
        .capacity(capacity)
        .work_stealing(stealing)
        .experimental_backend(match backend {
            "mutex" => Backend::Mutex,
            "embedded" => Backend::Embedded,
            _ => panic!("unknown backend {backend}"),
        })
        .io_driver(match driver {
            "thread" => IoDriver::ReactorThread,
            "worker" => IoDriver::Worker,
            _ => panic!("unknown driver {driver}"),
        });
    if let Some(limit) = embedded {
        builder = builder.max_embedded_size(limit);
    }
    let runtime = builder.build().unwrap();
    // Never label a fallback as the worker driver.
    let polling = if driver == "worker" { workers } else { 0 };
    assert_eq!(runtime.polling_workers(), polling);
    runtime
}

pub fn tokio_runtime(workers: usize) -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()
        .unwrap()
}

/// Each layout limit with each driver, and Tokio.
pub const LAYOUTS: [(&str, Option<usize>); 11] = [
    ("mutex-thread", None),
    ("mutex-worker", None),
    ("embedded-thread", Some(0)),
    ("embedded-worker", Some(0)),
    ("embedded-thread", Some(512)),
    ("embedded-worker", Some(512)),
    ("embedded-thread", Some(2048)),
    ("embedded-worker", Some(2048)),
    ("embedded-thread", Some(16384)),
    ("embedded-worker", Some(16384)),
    ("tokio", None),
];

/// A name such as `embedded-thread/2048`.
pub fn layout_name(label: &str, limit: Option<usize>) -> String {
    limit.map_or(label.into(), |limit| format!("{label}/{limit}"))
}
