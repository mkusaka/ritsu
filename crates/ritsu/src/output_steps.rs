// Take the sender only together with a value to deliver. Otherwise the
// sender stays, and dropping it reports a cancellation.
macro_rules! output_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn settle_output<S,R>(sender: &mut Option<S>, outcome: Option<R>) -> Option<(S,R)> {
                match outcome {
                    Some(value) => Some((sender.take().unwrap(), value)),
                    None => None,
                }
            }
        }
    };
}
