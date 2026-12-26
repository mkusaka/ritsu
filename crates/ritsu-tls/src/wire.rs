//! Ciphertext transport. Independent of the TLS state machine.
use ritsu::io::{AsyncRead, AsyncWrite, Transfer};
use std::{
    future::Future,
    io,
    pin::Pin,
    task::{ready, Context, Poll},
};

/// Room for one record of maximum size with its header and expansion.
const INPUT: usize = 18 * 1024;

struct Sent<S> {
    io: S,
    buffer: Vec<u8>,
    result: io::Result<()>,
}

/// Own the stream and the bytes for the whole send. A write that made
/// unreported progress before suspending can then always be resumed.
async fn send<S: AsyncWrite>(mut io: S, buffer: Vec<u8>) -> Sent<S> {
    let result = Transfer::new(&buffer[..]).write_all(&mut io).await;
    Sent { io, buffer, result }
}

enum Slot<S> {
    Idle(S),
    Sending(Pin<Box<dyn Future<Output = Sent<S>> + Send>>),
    /// Only while moving between the other two states.
    Moving,
}

enum Fault {
    Fresh(io::Error),
    Reported(io::ErrorKind),
}

/// The stream, at most one send in progress, and unprocessed input.
pub(crate) struct Wire<S> {
    slot: Slot<S>,
    spare: Vec<u8>,
    fault: Option<Fault>,
    input: Vec<u8>,
    start: usize,
    end: usize,
}

impl<S: AsyncRead + AsyncWrite + 'static> Wire<S> {
    pub(crate) fn new(io: S) -> Self {
        Self {
            slot: Slot::Idle(io),
            spare: Vec::new(),
            fault: None,
            input: vec![0; INPUT],
            start: 0,
            end: 0,
        }
    }

    pub(crate) fn get_ref(&self) -> Option<&S> {
        match &self.slot {
            Slot::Idle(io) => Some(io),
            _ => None,
        }
    }

    /// Finish the current send, if any. Its failure is kept for [`Self::check`].
    pub(crate) fn poll_idle(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if let Slot::Sending(operation) = &mut self.slot {
            let mut sent = ready!(operation.as_mut().poll(cx));
            self.slot = Slot::Idle(sent.io);
            sent.buffer.clear();
            self.spare = sent.buffer;
            if let Err(error) = sent.result {
                self.fault = Some(Fault::Fresh(error));
            }
        }
        Poll::Ready(())
    }

    /// A failed send may have torn a record, so the failure is permanent.
    /// The original error is returned once and its kind afterwards.
    pub(crate) fn check(&mut self) -> io::Result<()> {
        match self.fault.take() {
            None => Ok(()),
            Some(Fault::Fresh(error)) => {
                self.fault = Some(Fault::Reported(error.kind()));
                Err(error)
            }
            Some(Fault::Reported(kind)) => {
                self.fault = Some(Fault::Reported(kind));
                Err(kind.into())
            }
        }
    }

    pub(crate) fn failed(&self) -> bool {
        self.fault.is_some()
    }

    /// Put back an error so that the next [`Self::check`] returns it in full.
    pub(crate) fn fail(&mut self, error: io::Error) {
        self.fault = Some(Fault::Fresh(error));
    }

    /// Queue a send of whatever `fill` appends. The wire must be idle.
    pub(crate) fn start(
        &mut self,
        fill: impl FnOnce(&mut Vec<u8>) -> io::Result<()>,
    ) -> io::Result<()> {
        fill(&mut self.spare)?;
        match std::mem::replace(&mut self.slot, Slot::Moving) {
            Slot::Idle(io) => {
                let buffer = std::mem::take(&mut self.spare);
                self.slot = Slot::Sending(Box::pin(send(io, buffer)));
                Ok(())
            }
            other => {
                self.slot = other;
                Err(io::Error::other("a TLS send is already in progress"))
            }
        }
    }

    /// Return unprocessed input, reading once if there is none. Empty means
    /// EOF. The wire must be idle. Progress is recorded in the same poll in
    /// which the stream reports it.
    pub(crate) async fn receive(&mut self) -> io::Result<&[u8]> {
        if self.start == self.end {
            let Slot::Idle(io) = &mut self.slot else {
                return Err(io::Error::other("a TLS send is still in progress"));
            };
            let count = loop {
                ritsu::coop::checkpoint().await;
                match io.read(&mut self.input).await {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => break result?,
                }
            };
            if count > self.input.len() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            self.start = 0;
            self.end = count;
        }
        Ok(&self.input[self.start..self.end])
    }

    pub(crate) fn consume(&mut self, count: usize) {
        self.start = self.end.min(self.start + count);
    }
}
