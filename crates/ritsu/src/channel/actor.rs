//! A typed MPSC mailbox with optional, single-use replies. No background
//! task is created. The application owns the actor loop and shutdown.
use super::{mpsc, RecvError, SendError, TryRecvError, TrySendError};
use crate::oneshot;
use std::fmt;

include!("actor_steps.rs");
macro_rules! run { ($($i:item)*)=>{$($i)*}; }
actor_steps!(run);

type Entry<M, R> = (M, Option<oneshot::Sender<R>>);
pub struct Address<M, R>(mpsc::Sender<Entry<M, R>>);
pub struct Mailbox<M, R>(mpsc::Receiver<Entry<M, R>>);

/// The actor may move the reply right into a separate task. Dropping it
/// without replying completes the caller with AskError::Abandoned.
pub struct Envelope<M, R> {
    pub message: M,
    pub reply: Option<oneshot::Sender<R>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AskError<M> {
    /// Admission failed and the original message is returned.
    Closed(M),
    /// The mailbox accepted the message but the response right was dropped.
    Abandoned,
}
impl<M> fmt::Display for AskError<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Closed(_) => "actor mailbox closed",
            Self::Abandoned => "actor dropped its reply",
        })
    }
}
impl<M: fmt::Debug> std::error::Error for AskError<M> {}

pub fn bounded<M, R>(capacity: usize) -> (Address<M, R>, Mailbox<M, R>) {
    let (send, recv) = mpsc::bounded(capacity);
    (Address(send), Mailbox(recv))
}

impl<M, R> Clone for Address<M, R> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<M, R> Address<M, R> {
    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }
    pub fn try_tell(&self, message: M) -> Result<(), TrySendError<M>> {
        self.0.try_send((message, None)).map_err(|e| match e {
            TrySendError::Full((m, _)) => TrySendError::Full(m),
            TrySendError::Closed((m, _)) => TrySendError::Closed(m),
        })
    }
    /// Wait for admission without allocating a response slot.
    pub async fn tell(&self, message: M) -> Result<(), SendError<M>> {
        self.0
            .send((message, None))
            .await
            .map_err(|e| SendError(e.0 .0))
    }
    /// Wait for admission and return a private response receiver. Dropping
    /// the receiver after admission cannot retract an accepted request.
    pub async fn request(&self, message: M) -> Result<oneshot::Receiver<R>, SendError<M>> {
        let (reply, receipt) = oneshot::channel();
        let result = self.0.send((message, Some(reply))).await.map_err(|e| e.0);
        admitted(result, receipt).map_err(SendError)
    }
    /// Await admission and the response. An abandoned call may already
    /// have caused side effects in the actor.
    pub async fn ask(&self, message: M) -> Result<R, AskError<M>> {
        let receipt = self
            .request(message)
            .await
            .map_err(|e| AskError::Closed(e.0))?;
        receipt.await.map_err(|_| AskError::Abandoned)
    }
}

impl<M, R> Mailbox<M, R> {
    /// Reject new requests and allow already accepted requests to drain.
    pub fn close(&self) -> bool {
        self.0.close()
    }
    pub async fn recv(&mut self) -> Result<Envelope<M, R>, RecvError> {
        let (message, reply) = self.0.recv().await?;
        Ok(Envelope { message, reply })
    }
    pub fn try_recv(&mut self) -> Result<Envelope<M, R>, TryRecvError> {
        let (message, reply) = self.0.try_recv()?;
        Ok(Envelope { message, reply })
    }
}
