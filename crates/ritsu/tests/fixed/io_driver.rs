use super::*;

#[test]
fn workers_poll_by_default_and_a_plain_local_executor_does_not() {
    assert_eq!(IoDriver::default(), IoDriver::Worker);
    let builder = || Runtime::builder().workers(2).capacity(4);
    for runtime in [
        Runtime::new(2, 4),
        Runtime::with_work_stealing(2, 4),
        builder().build(),
    ] {
        assert_eq!(runtime.unwrap().polling_workers(), 2);
    }
    let runtime = builder().io_driver(IoDriver::ReactorThread).build();
    assert_eq!(runtime.unwrap().polling_workers(), 0);
    assert!(!LocalExecutor::new().polls_io());
    assert!(!LocalExecutor::default().polls_io());
}
