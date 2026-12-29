// Shared by the experimental server and the transport replay tests.
use ritsu::io::{PollRead, PollState, PollWrite};
use ritsu_http_proto::h2::{
    frame::{self, Codec, Frame},
    streams::{Action, Error, Streams},
};
use std::{
    collections::VecDeque,
    future::poll_fn,
    task::{Context, Poll},
};

pub(crate) mod driver;
pub(crate) mod mail;
mod slot;
#[cfg(test)]
mod tests;

pub(crate) const PAGE: usize = 16384;
const FULL: Error = Error::EnhanceYourCalm;

struct Wire<S> {
    io: S,
    state: PollState,
    codec: Codec,
    buf: Box<[u8]>,
    pos: usize,
    end: usize,
    partial: Option<u64>,
    idle: Option<u64>,
    controls: VecDeque<Action<'static>>,
    initial: bool,
    dirty: bool,
    // Absolute byte frontiers, including the server preface and frame headers.
    selected: u64,
    flushed: u64,
    terminal: bool,
}

impl<S: PollRead + PollWrite> Wire<S> {
    fn new(io: S) -> Self {
        let codec = Codec::new();
        Self {
            io,
            state: PollState::new(),
            selected: codec.pending().len() as u64,
            codec,
            buf: vec![0; PAGE].into_boxed_slice(),
            pos: 0,
            end: 0,
            partial: Some(0),
            idle: Some(0),
            controls: VecDeque::with_capacity(128),
            initial: true,
            dirty: false,
            flushed: 0,
            terminal: false,
        }
    }

    fn deadline(&self) -> u64 {
        self.partial
            .map_or(u64::MAX, |t| t + 10000)
            .min(self.idle.map_or(u64::MAX, |t| t + 60000))
    }

    // A read opens one batch. Launch nothing from it until the suffix is empty.
    fn read(&mut self, cx: &mut Context<'_>, now: u64) -> Result<(), Error> {
        if self.terminal || now >= self.deadline() || self.controls.len() >= 128 {
            return Err(FULL);
        }
        if self.pos == self.end {
            match self.io.poll_read(&mut self.state, cx, &mut self.buf) {
                Poll::Ready(Ok(0) | Err(_)) => return Err(Error::Cancel),
                Poll::Ready(Ok(n)) => {
                    self.pos = 0;
                    self.end = n;
                }
                Poll::Pending => {
                    self.pos = 0;
                    self.end = 0;
                }
            }
        }
        Ok(())
    }

    fn next(&mut self, now: u64) -> Result<Option<Frame<'_>>, Error> {
        if self.terminal || self.controls.len() >= 128 {
            return Err(FULL);
        }
        if self.pos == self.end {
            return Ok(None);
        }
        self.partial.get_or_insert(now);
        let (n, result) = self.codec.receive(&self.buf[self.pos..self.end]);
        self.pos += n;
        let frame = result.map_err(|e| match e {
            frame::Error::FrameSize => Error::FrameSize,
            frame::Error::FlowControl => Error::FlowControl,
            frame::Error::EnhanceYourCalm => FULL,
            _ => Error::Protocol,
        })?;
        if frame.is_some() {
            self.partial = None;
        }
        Ok(frame)
    }

    fn send(&mut self, ty: u8, flags: u8, id: u32, data: &[u8]) {
        if self.codec.pending().is_empty() {
            self.codec
                .send(ty, flags, id, data)
                .expect("reserved output");
        } else {
            self.codec
                .append(ty, flags, id, data)
                .expect("reserved batch");
        }
        self.selected += 9 + data.len() as u64;
    }

    fn control(&mut self, streams: &mut Streams) -> bool {
        let Some(action) = self.controls.pop_front() else {
            return false;
        };
        match action {
            Action::Ack => self.send(4, 1, 0, &[]),
            Action::Pong(bytes) => self.send(6, 1, 0, &bytes),
            Action::Reset(id, error) => self.send(3, 0, id, &(error as u32).to_be_bytes()),
            _ => unreachable!(),
        }
        streams.control_sent();
        true
    }

    // One transport attempt. Never retry Pending in a loop or infer progress from readiness.
    fn write(&mut self, cx: &mut Context<'_>, streams: &mut Streams) -> Result<bool, Error> {
        let pending = self.codec.pending();
        if pending.is_empty() {
            return Ok(false);
        }
        streams.written(0, true);
        match self.io.poll_write(&mut self.state, cx, pending) {
            Poll::Pending => Ok(false),
            Poll::Ready(Ok(0) | Err(_)) => Err(Error::Cancel),
            Poll::Ready(Ok(n)) => {
                assert!(self.codec.advance(n));
                self.dirty = true;
                streams.written(n as u32, true);
                if self.initial && self.codec.pending().is_empty() {
                    self.initial = false;
                    streams.settings_written();
                }
                Ok(true)
            }
        }
    }

    fn flush(
        &mut self,
        cx: &mut Context<'_>,
        streams: &mut Streams,
        more: bool,
    ) -> Result<(), Error> {
        let partial = !self.codec.pending().is_empty();
        if self.dirty {
            match self.io.poll_flush(&mut self.state, cx) {
                Poll::Pending => return Ok(()),
                Poll::Ready(Err(_)) => return Err(Error::Cancel),
                Poll::Ready(Ok(())) => {
                    self.flushed = self.selected - self.codec.pending().len() as u64;
                    self.dirty = false;
                }
            }
        }
        streams.written(0, partial || more || !self.controls.is_empty());
        Ok(())
    }

    fn goaway(&mut self, last: u32, e: Error) {
        let mut bytes = [0; 8];
        bytes[..4].copy_from_slice(&last.to_be_bytes());
        bytes[4..].copy_from_slice(&(e as u32).to_be_bytes());
        self.send(7, 0, 0, &bytes);
    }

    // Closing with unread input resets the connection, which can destroy output that the
    // peer has not read yet. Announce the end and discard the rest, past the codec.
    async fn linger(&mut self) {
        if poll_fn(|cx| self.io.poll_close_write(&mut self.state, cx))
            .await
            .is_err()
        {
            return;
        }
        while let Ok(1..) =
            poll_fn(|cx| self.io.poll_read(&mut self.state, cx, &mut self.buf)).await
        {
            // The caller looks at its limit in between, however fast the peer sends.
            ritsu::coop::yield_now().await;
        }
    }

    fn fail(&mut self, cx: &mut Context<'_>, last: u32, e: Error) {
        if std::mem::replace(&mut self.terminal, true) {
            return;
        }
        if e == Error::Cancel {
            return;
        }
        // Give the committed suffix one chance. Never splice GOAWAY into it.
        if !self.codec.pending().is_empty() {
            if let Poll::Ready(Ok(n)) =
                self.io
                    .poll_write(&mut self.state, cx, self.codec.pending())
            {
                assert!(self.codec.advance(n));
            }
        }
        if self.codec.pending().is_empty() {
            self.goaway(last, e);
            let _ = self
                .io
                .poll_write(&mut self.state, cx, self.codec.pending());
            let _ = self.io.poll_flush(&mut self.state, cx);
        }
    }
}
