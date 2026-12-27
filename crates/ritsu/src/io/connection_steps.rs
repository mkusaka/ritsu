// A writable socket may still carry a pending connect error. Inspect
// that error first and transfer the stream only after a peer is present.
macro_rules! connection_steps {
    ($emit:ident) => {
        $emit! {
            fn poll_ready(count:usize)->bool {
                count!=0
            }
            fn connected<S,E,A,F:FnOnce(&S)->Result<A,E>>(stream:S,status:Result<Option<E>,E>,peer:F)->Result<S,E> {
                match status {
                    Err(e) | Ok(Some(e)) => Err(e),
                    Ok(None) => match peer(&stream) {
                        Ok(_) => Ok(stream),
                        Err(e) => Err(e),
                    },
                }
            }
        }
    };
}
