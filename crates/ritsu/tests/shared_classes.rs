//! Separate test binary because this changes a process-wide thread limit.
use ritsu::{blocking, fs::FileSystem, time::timeout, LocalExecutor};
use std::{num::NonZeroUsize, sync::mpsc, thread, time::Duration};

#[test]
fn shared_files_and_resolution_progress_while_general_work_is_saturated() {
    blocking::set_max_threads(NonZeroUsize::new(1).unwrap());
    let (started, wait) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let worker = thread::spawn(move || {
        LocalExecutor::new()
            .run_until(blocking::spawn(move || {
                started.send(()).unwrap();
                gate.recv_timeout(Duration::from_secs(30)).unwrap();
            }))
            .unwrap();
    });
    wait.recv_timeout(Duration::from_secs(10)).unwrap();
    let result = LocalExecutor::new().run_until(timeout(Duration::from_secs(5), async {
        let fs = FileSystem::shared();
        assert!(fs.metadata(std::env::temp_dir()).await.unwrap().is_dir());
        let addresses = fs.resolve("localhost", 81).await.unwrap();
        assert_eq!(addresses[0].port(), 81);
    }));
    release.send(()).unwrap();
    worker.join().unwrap();
    result.expect("general work blocked an independent class");
}
