// Shared by driver and proof.
macro_rules! readiness_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn next_token(previous: u64) -> Option<u64> {
                if previous == u64::MAX { None } else { Some(previous + 1) }
            }
            fn wait_if_registered<T>(listener: &mut Option<T>)->Option<T> {listener.take()}
            fn directions(read: bool, write: bool, end: bool) -> (bool, bool) {
                (read || end, write || end)
            }
        }
    }
}
