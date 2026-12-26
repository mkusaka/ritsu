// Keep the order of the effects explicit. The production hooks use the
// pinned body, guard, admission credit and shared receipt. The proof
// substitutes their typed permissions and the lane release history.
macro_rules! exit_steps {
    ($reservation:expr, $poll:expr, $cancelled:expr,
     destroy: $destroy:expr, unlock: $unlock:expr,
     release: |$credit:ident| $release:expr,
     resolve: |$result:ident| $resolve:expr,
     discard: |$rejected:ident| $discard:expr $(,)?) => {{
        let Some(($credit, outcome)) = settle_poll($reservation, $poll, $cancelled) else {
            $unlock;
            return Poll::Pending;
        };
        let clean = $destroy;
        $unlock;
        $release;
        let ($result, $rejected) = after_cleanup(outcome, Err($cancelled), clean);
        $resolve;
        $discard;
        Poll::Ready(())
    }};
}
