// Outer None or Err means the failed attempt must retry after registration.
// The full branch retains the exact value across a pending send.
macro_rules! mailbox_retry {
    ($emit:ident) => {
        $emit! {
            fn resolve_send<T>(attempt:Result<(),TrySendError<T>>)->Result<Result<(),T>,T> {
                match attempt {
                    Ok(()) => Ok(Ok(())),
                    Err(TrySendError::Closed(v)) => Ok(Err(v)),
                    Err(TrySendError::Full(v)) => Err(v),
                }
            }
            fn resolve_receive<T>(attempt:Result<T,RecvError>)->Option<Option<T>> {
                match attempt {
                    Ok(v) => Some(Some(v)),
                    Err(RecvError::Closed) => Some(None),
                    Err(RecvError::Empty) => None,
                }
            }
        }
    };
}
