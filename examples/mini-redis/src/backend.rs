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
