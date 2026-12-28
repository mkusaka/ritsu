// Take the sender only together with a value to deliver. Otherwise the
// sender stays, and dropping it reports a cancellation.
#[cfg_attr(verus_only, verus_spec(out =>
    requires old(sender).is_some(),
    ensures match outcome {
        Some(value) => out == Some((old(sender).unwrap(), value)) && final(sender).is_none(),
        None => out.is_none() && *final(sender) == *old(sender),
    },
))]
fn settle_output<S, R>(sender: &mut Option<S>, outcome: Option<R>) -> Option<(S, R)> {
    let value = outcome?;
    Some((sender.take().unwrap(), value))
}
