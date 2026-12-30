use super::runtimes;

#[test]
fn only_native_worker_drivers_poll_on_workers() {
    let native = cfg!(any(target_os = "linux", target_os = "macos"));
    for start in runtimes::ALL {
        assert_eq!(start(2, 4).unwrap().polling_workers(), 0);
    }
    if !cfg!(miri) {
        for start in runtimes::POLLING {
            assert_eq!(
                start(2, 4).unwrap().polling_workers(),
                if native { 2 } else { 0 }
            );
        }
    }
}
