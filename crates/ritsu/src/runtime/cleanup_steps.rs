#[allow(unused_macros)] // Used by local output, not by collected results.
macro_rules! cleanup_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn after_cleanup<T>(result:T, cancelled:T, clean:bool) -> (T, Option<T>) {
                if clean { (result, None) } else { (cancelled, Some(result)) }
            }
        }
    };
}

// The two-callback panic ledger of a remote task. Local
// tasks and the Loom result selector use only after_cleanup above.
#[allow(unused_macros)]
macro_rules! panic_steps {
    ($wrapper:ident) => {
        $wrapper! {
            // Return whether an earlier panic already explains the result.
            fn record(&mut self, payload: Payload) -> bool {
                if self.caught {
                    self.later = Some(payload);
                    return true;
                }
                self.caught = true;
                self.reported = Some(payload);
                false
            }

            // A destructor failure replaces a value or a cancellation.
            fn keeps_result(&mut self, destroyed: Result<(), Payload>) -> bool {
                match destroyed {
                    Ok(()) => true,
                    Err(payload) => self.record(payload),
                }
            }

            fn take_reason(&mut self) -> Option<Payload> {
                self.reported.take()
            }

            fn outcome<T>(&mut self, value: Option<T>) -> Result<T, JoinError> {
                match value {
                    Some(v) => Ok(v),
                    None => Err(self.reason()),
                }
            }
        }
    };
}

// A pending join_all owns its completed prefix until the caller receives
// the entire vector. Do not let ordinary Vec drop glue run those destructors
// together on cancellation.
#[allow(unused_macros)]
macro_rules! collection_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn take_collected<T>(items: &mut Vec<T>) -> Vec<T> {
                let mut ready = Vec::new();
                std::mem::swap(items, &mut ready);
                ready
            }

            fn retire_collected<T>(items: Vec<T>, dispose: impl Fn(T)) {
                for value in items {
                    dispose(value);
                }
            }
        }
    };
}
