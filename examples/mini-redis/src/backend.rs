#[cfg(not(feature = "compat"))]
pub(crate) use ritsu::{
    channel::{broadcast, mpsc, mpsc::bounded as channel, oneshot},
    select,
    sync::{Notify, Semaphore},
};

#[cfg(feature = "compat")]
pub(crate) use tokio::{
    select,
    sync::{broadcast, mpsc, mpsc::channel, oneshot, Notify, Semaphore},
};

pub(crate) fn submission_error<F>(error: ritsu::runtime::SpawnError<F>) -> std::io::Error {
    use ritsu::runtime::SpawnErrorKind::*;
    use std::io::{Error, ErrorKind};
    let kind = match error.kind() {
        Full => ErrorKind::WouldBlock,
        Closed => ErrorKind::BrokenPipe,
        InvalidWorker => ErrorKind::InvalidInput,
    };
    Error::new(kind, error.to_string())
}
