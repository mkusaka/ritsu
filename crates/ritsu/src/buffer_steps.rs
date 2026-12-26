// Shared with the executable ownership proof. Every route consumes one
// owner. The read bound is the initialized length even for spare capacity.
macro_rules! buffer_steps {
    ($wrapper:ident) => {
        $wrapper! {
            pub(crate) enum Transfer<T> {
                Cancelled(T),
                Empty(T),
                Read(T, usize),
                Write(T),
            }

            pub(crate) fn route_buffer<T: AsRef<[u8]>>(started: bool, write: bool, buffer: T) -> Transfer<T> {
                let len = initialized(&buffer);
                match dispatch(started, len, write) {
                    Dispatch::Cancelled => Transfer::Cancelled(buffer),
                    Dispatch::Empty => Transfer::Empty(buffer),
                    Dispatch::Read => Transfer::Read(buffer, len),
                    Dispatch::Write => Transfer::Write(buffer),
                }
            }

            pub(crate) fn checked_buffer<T: AsRef<[u8]>, E>(buffer: T, result: Result<usize, E>, invalid: E)
                -> (T, Result<usize, E>)
            {
                let bounded = match result {
                    Ok(n) => if n <= initialized(&buffer) { Ok(n) } else { Err(invalid) },
                    Err(e) => Err(e),
                };
                (buffer, bounded)
            }
        }
    };
}
