// One cancellation under the channel mutex. The role's ticket is live.
// Its registration is either returned or already selected. Only the
// latter can cause one eligible peer to be selected in the same turn.
macro_rules! cancel_retry {
    ($remove:expr, $ready:expr, $select:expr) => {{
        let (retired, _) = $remove;
        let wake = if transfer_retry(retired.is_some(), $ready) {
            $select
        } else {
            None
        };
        (retired, wake)
    }};
}
