// Same transitions drive all channel topologies and the executable Verus client.
macro_rules! channel_steps {
    ($wrapper:ident) => {
        $wrapper! {
            #[derive(Debug, PartialEq, Eq)]
            pub enum TrySendError<T> {
                Full(T),
                Closed(T),
            }
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            pub enum TryRecvError {
                Empty,
                Closed,
            }
            fn commit<T>(queue: &mut VecDeque<T>, closed: bool, limit: usize, value: T) -> Result<(), TrySendError<T>> {
                if closed {
                    Err(TrySendError::Closed(value))
                } else if queue.len() >= limit {
                    Err(TrySendError::Full(value))
                } else {
                    queue.push_back(value);
                    Ok(())
                }
            }
            fn consume<T>(queue: &mut VecDeque<T>, closed: bool) -> Result<T, TryRecvError> {
                match queue.pop_front() {
                    Some(value) => Ok(value),
                    None => if closed { Err(TryRecvError::Closed) } else { Err(TryRecvError::Empty) },
                }
            }
            fn seal(closed: &mut bool) -> bool {
                let changed = !*closed;
                *closed = true;
                changed
            }
        }
    };
}
