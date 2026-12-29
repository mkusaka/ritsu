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
    payload: Option<(mail::Command, usize)>,
    buf: Vec<u8>,
    // Validated unpadded DATA spanning reads: stream, flags, length, filled.
    incoming: Option<(u32, u8, usize, usize)>,
    next_header: bool,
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
            payload: None,
            buf: vec![0; PAGE],
            incoming: None,
            next_header: false,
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
            let dst = match self.incoming {
                Some((_, _, len, filled)) => &mut self.buf[filled..len],
                // A full DATA frame needs two reads anyway. Split before the body
                // rather than moving almost a page to fit its last nine bytes.
                None if self.next_header => &mut self.buf[..9],
                None => &mut self.buf[..],
            };
            match self.io.poll_read(&mut self.state, cx, dst) {
                Poll::Ready(Ok(0) | Err(_)) => return Err(Error::Cancel),
                Poll::Ready(Ok(n)) => {
                    self.next_header = false;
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
        if let Some((stream, flags, len, filled)) = self.incoming {
            self.pos = self.end;
            if filled + self.end < len {
                self.incoming = Some((stream, flags, len, filled + self.end));
                return Ok(None);
            }
            self.incoming = None;
            self.next_header = flags & 1 == 0;
            self.partial = None;
            return Ok(Some(Frame {
                stream,
                flags,
                len,
                payload: frame::Payload::Data(&self.buf[..len]),
            }));
        }
        let input = &self.buf[self.pos..self.end];
        if let Some((stream, flags, len)) = self.codec.data_header(input) {
            if len >= PAGE / 2 && input.len() < len + 9 {
                let filled = input.len() - 9;
                self.buf.copy_within(self.pos + 9..self.end, 0);
                self.incoming = Some((stream, flags, len, filled));
                self.pos = self.end;
                return Ok(None);
            }
        }
        let (n, result) = self.codec.receive(input);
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

    fn pending(&self) -> usize {
        self.codec.pending().len()
            + self
                .payload
                .as_ref()
                .map_or(0, |(c, pos)| c.bytes.len() - pos)
    }

    fn data(&mut self, id: u32, cmd: mail::Command, offset: usize) {
        let len = cmd.bytes.len() - offset;
        self.codec
            .data_prefix(id, cmd.end, len)
            .expect("reserved DATA");
        self.selected += 9 + len as u64;
        self.payload = Some((cmd, offset));
    }

    fn attempt(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<usize>> {
        use std::io::IoSlice;
        let prefix = self.codec.pending();
        let result = if let Some((cmd, offset)) = &self.payload {
            let data = &cmd.bytes[*offset..];
            if prefix.is_empty() {
                self.io.poll_write(&mut self.state, cx, data)
            } else {
                self.io.poll_write_vectored(
                    &mut self.state,
                    cx,
                    &[IoSlice::new(prefix), IoSlice::new(data)],
                )
            }
        } else {
            self.io.poll_write(&mut self.state, cx, prefix)
        };
        if let Poll::Ready(Ok(n)) = result {
            let header = n.min(prefix.len());
            assert!(self.codec.advance(header));
            if n > header {
                let (cmd, pos) = self.payload.as_mut().expect("over-reported write");
                assert!(n - header <= cmd.bytes.len() - *pos);
                *pos += n - header;
                if *pos == cmd.bytes.len() {
                    self.payload = None;
                }
            }
        }
        result
    }

    // One transport attempt. Never retry Pending in a loop or infer progress from readiness.
    fn write(&mut self, cx: &mut Context<'_>, streams: &mut Streams) -> Result<bool, Error> {
        if self.pending() == 0 {
            return Ok(false);
        }
        streams.written(0, true);
        match self.attempt(cx) {
            Poll::Pending => Ok(false),
            Poll::Ready(Ok(0) | Err(_)) => Err(Error::Cancel),
            Poll::Ready(Ok(n)) => {
                self.dirty = true;
                streams.written(n as u32, true);
                if self.initial && self.pending() == 0 {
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
        let partial = self.pending() != 0;
        if self.dirty {
            match self.io.poll_flush(&mut self.state, cx) {
                Poll::Pending => return Ok(()),
                Poll::Ready(Err(_)) => return Err(Error::Cancel),
                Poll::Ready(Ok(())) => {
                    self.flushed = self.selected - self.pending() as u64;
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
        if self.pending() != 0 {
            let _ = self.attempt(cx);
        }
        if self.pending() == 0 {
            self.goaway(last, e);
            let _ = self
                .io
                .poll_write(&mut self.state, cx, self.codec.pending());
            let _ = self.io.poll_flush(&mut self.state, cx);
        }
    }
}
