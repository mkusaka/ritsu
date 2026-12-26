// A failed channel send returns the original reaper closure. Calling
// it locally keeps the frozen payload alive through the same drain.
macro_rules! reaper_steps {
    ($emit:ident) => {
        $emit! {
            fn fallback<T>(sent:Result<(),TrySendError<T>>)->Option<T> {
                match sent {
                    Ok(())=>None,
                    Err(TrySendError::Full(work))=>Some(work),
                    Err(TrySendError::Closed(work))=>Some(work),
                }
            }
        }
    };
}
