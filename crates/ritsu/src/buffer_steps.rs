// Shared with the executable ownership proof. Every route consumes one
// vector. The read bound is the initialized length even for spare capacity.
macro_rules! buffer_steps {
    ($wrapper:ident) => {
        $wrapper! {
            pub(crate) enum Transfer<T> {
                Cancelled(Vec<T>),
                Empty(Vec<T>),
                Read(Vec<T>, usize),
                Write(Vec<T>),
            }

            pub(crate) fn route_buffer<T>(started: bool, write: bool, buffer: Vec<T>) -> Transfer<T> {
                let len = buffer.len();
                match dispatch(started, len, write) {
                    Dispatch::Cancelled => Transfer::Cancelled(buffer),
                    Dispatch::Empty => Transfer::Empty(buffer),
                    Dispatch::Read => Transfer::Read(buffer, len),
                    Dispatch::Write => Transfer::Write(buffer),
                }
            }

            pub(crate) fn checked_buffer<T, E>(buffer: Vec<T>, result: Result<usize, E>, invalid: E)
                -> (Vec<T>, Result<usize, E>)
            {
                let bounded = match result {
                    Ok(n) => if n <= buffer.len() { Ok(n) } else { Err(invalid) },
                    Err(e) => Err(e),
                };
                (buffer, bounded)
            }
        }
    };
}
