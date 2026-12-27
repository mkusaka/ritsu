//! A typed MPSC mailbox with optional, single-use replies. No background
//! task is created. The application owns the actor loop and shutdown.
use super::{mpsc, RecvError, SendError, TryRecvError, TrySendError};
use crate::oneshot;
use std::{fmt, future::Future};

#[path = "actor_steps.rs"]
mod actor_steps;
use actor_steps::admitted;

type Entry<M, R> = (M, Option<oneshot::Sender<R>>);
/// A cloneable handle for sending messages `M` and awaiting replies `R`.
///
/// Dropping the last clone closes the mailbox. Accepted messages can still be
/// received.
pub struct Address<M, R>(mpsc::Sender<Entry<M, R>>);
/// The actor's receiving side. Dropping it closes the mailbox and discards
/// queued messages, which completes their callers with
/// [`AskError::Abandoned`].
pub struct Mailbox<M, R>(mpsc::Receiver<Entry<M, R>>);

/// A received message with its optional reply right.
///
/// The actor may move the reply right into a separate task. Dropping it
/// without replying completes the caller with [`AskError::Abandoned`].
pub struct Envelope<M, R> {
    /// The message as sent.
    pub message: M,
    /// Present for [`Address::ask`] and [`Address::request`], None for
    /// [`Address::tell`] and [`Address::try_tell`].
    pub reply: Option<oneshot::Sender<R>>,
}

/// Why [`Address::ask`] produced no reply.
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

/// Create a mailbox holding at most `capacity` messages.
///
/// ```
/// use ritsu::{channel::actor, future, LocalExecutor};
///
/// let (address, mut mailbox) = actor::bounded::<u32, u32>(4);
/// LocalExecutor::new().run_until(async {
///     let actor = async {
///         while let Ok(envelope) = mailbox.recv().await {
///             if let Some(reply) = envelope.reply {
///                 let _ = reply.send(envelope.message * 2);
///             }
///         }
///     };
///     let client = async move {
///         assert_eq!(address.ask(21).await, Ok(42));
///         // Dropping the only address ends the actor loop.
///     };
///     future::join(actor, client).await;
/// });
/// ```
///
/// # Panics
/// Panics if the capacity is zero or `usize::MAX`.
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
    /// Whether the mailbox rejects new messages.
    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }
    /// Send without a reply and without waiting for capacity.
    pub fn try_tell(&self, message: M) -> Result<(), TrySendError<M>> {
        self.0.try_send((message, None)).map_err(|e| match e {
            TrySendError::Full((m, _)) => TrySendError::Full(m),
            TrySendError::Closed((m, _)) => TrySendError::Closed(m),
        })
    }
    /// Wait for capacity and send without a reply. Dropping the future before it
    /// completes discards the message.
    pub fn tell(&self, message: M) -> impl Future<Output = Result<(), SendError<M>>> + '_ {
        let send = self.0.send((message, None));
        async move { send.await.map_err(|e| SendError(e.0 .0)) }
    }
    /// Wait for capacity, send, and return a receiver for the reply.
    ///
    /// Dropping this future before it completes discards the message. Dropping the
    /// returned receiver afterwards does not retract the accepted request.
    pub fn request(
        &self,
        message: M,
    ) -> impl Future<Output = Result<oneshot::Receiver<R>, SendError<M>>> + '_ {
        // Protect the message immediately but allocate the reply only on poll.
        let mut input = super::SendInput(Some(message));
        async move {
            let (reply, receipt) = oneshot::channel();
            let send = self.0.send((input.take(), Some(reply)));
            drop(input);
            let result = send.await.map_err(|e| e.0);
            admitted(result, receipt).map_err(SendError)
        }
    }
    /// Send and wait for the reply.
    ///
    /// Dropping the future while it waits for the reply does not retract the
    /// request. An [`AskError::Abandoned`] or cancelled call may already have
    /// caused side effects in the actor.
    pub fn ask(&self, message: M) -> impl Future<Output = Result<R, AskError<M>>> + '_ {
        let request = self.request(message);
        async move {
            let receipt = request.await.map_err(|e| AskError::Closed(e.0))?;
            receipt.await.map_err(|_| AskError::Abandoned)
        }
    }
}

impl<M, R> Mailbox<M, R> {
    /// Reject new requests and allow already accepted requests to drain. Returns
    /// true only for the call that closed the mailbox.
    pub fn close(&self) -> bool {
        self.0.close()
    }
    /// Wait for the oldest message. Fails once the mailbox is closed and drained.
    /// Dropping a pending receive consumes nothing.
    pub async fn recv(&mut self) -> Result<Envelope<M, R>, RecvError> {
        let (message, reply) = self.0.recv().await?;
        Ok(Envelope { message, reply })
    }
    /// Take the oldest message without waiting.
    pub fn try_recv(&mut self) -> Result<Envelope<M, R>, TryRecvError> {
        let (message, reply) = self.0.try_recv()?;
        Ok(Envelope { message, reply })
    }
}
