// Shared by the experimental server and the transport replay tests.
use ritsu::io::{poll_read_some, PollRead, PollState, PollWrite};
use ritsu_http_proto::h2::{
    frame::{self, Codec, Frame},
    streams::{self, Action, Error, Key, Streams},
};
use std::{
    collections::VecDeque,
    future::poll_fn,
    task::{Context, Poll},
};

mod credit;
pub(crate) mod driver;
mod ledger;
mod locked;
pub(crate) mod mail;
mod output;
mod request_pages;
mod routes;
/// The fuzz target's scripted connection, only in the test replay crate.
#[cfg(feature = "scripted-peer")]
#[path = "peer_tests.rs"]
pub mod scripted_peer;
mod settlement;
mod slot;
#[cfg(test)]
mod tests;

pub(crate) use request_pages::PAGE;
const FULL: Error = Error::EnhanceYourCalm;
// Two headers plus a small window remainder; only the bounded prefix may move.
const DATA_PREFIX: usize = 9 + 16 + 9;

impl output::Payload for mail::Command {
    fn data(&self) -> &[u8] {
        &self.bytes
    }
}

impl credit::Command for mail::Command {
    fn headers(&self) -> bool {
        self.headers
    }
    fn end(&self) -> bool {
        self.end
    }
}

struct Writer<'a, 'b, S>(&'a mut S, &'a mut PollState, &'a mut Context<'b>);
impl<S: PollWrite> output::Transport for Writer<'_, '_, S> {
    fn write(&mut self, v: [&[u8]; 5]) -> Result<Option<usize>, ()> {
        use std::io::IoSlice;
        let (result, total) = if v[2].is_empty() && v[4].is_empty() {
            (self.0.poll_write(self.1, self.2, v[0]), v[0].len())
        } else {
            // A scalar-only adapter may write just the first nonempty slice.
            let mut parts = [IoSlice::new(&[]); 5];
            let mut n = 0;
            for bytes in v {
                if !bytes.is_empty() {
                    parts[n] = IoSlice::new(bytes);
                    n += 1;
                }
            }
            (
                self.0.poll_write_vectored(self.1, self.2, &parts[..n]),
                v.iter().map(|part| part.len()).sum(),
            )
        };
        match result {
            Poll::Pending => Ok(None),
            // The proof of the output takes a count within what was offered.
            Poll::Ready(Ok(n)) if n <= total => Ok(Some(n)),
            Poll::Ready(_) => Err(()),
        }
    }
    fn flush(&mut self) -> Result<bool, ()> {
        match self.0.poll_flush(self.1, self.2) {
            Poll::Pending => Ok(false),
            Poll::Ready(r) => r.map(|()| true).map_err(|_| ()),
        }
    }
}

struct Wire<S> {
    io: S,
    state: PollState,
    codec: Codec,
    payload: output::Chain<mail::Command>,
    buf: Vec<u8>,
    // Validated unpadded DATA spanning reads: stream, flags, length, filled.
    incoming: Option<(u32, u8, usize, usize)>,
    next_header: bool,
    header_prefix: u8,
    pos: usize,
    end: usize,
    partial: Option<u64>,
    idle: Option<u64>,
    patience: u64,
    heard: bool,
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
            payload: output::Chain {
                first: None,
                second: None,
            },
            buf: vec![0; PAGE],
            incoming: None,
            next_header: false,
            header_prefix: 0,
            pos: 0,
            end: 0,
            partial: Some(0),
            idle: Some(0),
            patience: 60000,
            heard: false,
            controls: VecDeque::with_capacity(128),
            initial: true,
            dirty: false,
            flushed: 0,
            terminal: false,
        }
    }

    fn deadline(&self) -> u64 {
        self.partial.map_or(u64::MAX, |t| t + 10000).min(
            self.idle
                .map_or(u64::MAX, |t| t.saturating_add(self.patience)),
        )
    }

    // A read opens one batch. Launch nothing from it until the suffix is empty.
    fn read(&mut self, cx: &mut Context<'_>, now: u64) -> Result<(), Error> {
        self.read_into(cx, now, &mut []).map(|_| ())
    }

    fn read_into(
        &mut self,
        cx: &mut Context<'_>,
        now: u64,
        header: &mut [u8],
    ) -> Result<usize, Error> {
        if self.terminal || self.controls.len() >= 128 {
            return Err(FULL);
        }
        if now >= self.deadline() {
            // Only the peer can finish a frame, but nobody owes a request.
            let slow = self.partial.is_some_and(|t| now >= t + 10000);
            return Err(if slow { FULL } else { Error::NoError });
        }
        if self.header_prefix != 0 {
            let filled = usize::from(self.header_prefix);
            match poll_read_some(&mut self.io, &mut self.state, cx, &mut self.buf[filled..9]) {
                Poll::Ready(Ok(0) | Err(_)) => return Err(Error::Cancel),
                Poll::Ready(Ok(n)) => {
                    self.heard = true;
                    if filled + n == 9 {
                        self.header_prefix = 0;
                        self.pos = 0;
                        self.end = 9;
                    } else {
                        self.header_prefix += n as u8;
                        self.pos = filled + n;
                        self.end = self.pos;
                    }
                }
                Poll::Pending => {
                    self.pos = 0;
                    self.end = 0;
                }
            }
            return Ok(0);
        }
        if self.pos == self.end {
            let dst = match self.incoming {
                Some((_, flags, len, filled)) if flags & 1 == 0 && len < PAGE / 2 => {
                    &mut self.buf[filled..len + header.len()]
                }
                Some((_, _, len, filled)) => &mut self.buf[filled..len],
                // A short DATA and the following header can share a read.
                None if self.next_header => &mut self.buf[..DATA_PREFIX],
                None => &mut self.buf[..],
            };
            match poll_read_some(&mut self.io, &mut self.state, cx, dst) {
                Poll::Ready(Ok(0) | Err(_)) => return Err(Error::Cancel),
                Poll::Ready(Ok(n)) => {
                    self.heard = true;
                    self.next_header = false;
                    self.pos = 0;
                    self.end = n;
                    if let Some((_, _, len, filled)) = self.incoming {
                        if n > len - filled {
                            // The page may move to the mailbox before the next turn.
                            return Ok(ledger::split_header(
                                dst,
                                &mut self.end,
                                len - filled,
                                header,
                            ));
                        }
                    }
                }
                Poll::Pending => {
                    self.pos = 0;
                    self.end = 0;
                }
            }
        }
        Ok(0)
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
        // A prefetched header suffix must not send the next DATA through the codec scratch.
        if self.pos != 0 && self.end - self.pos < 9 {
            self.buf.copy_within(self.pos..self.end, 0);
            self.header_prefix = (self.end - self.pos) as u8;
            self.pos = self.end;
            return Ok(None);
        }
        let input = &self.buf[self.pos..self.end];
        if let Some((stream, flags, len)) = self.codec.data_header(input) {
            // A tiny window remainder between pages must not lose header alignment.
            if (len >= PAGE / 2 || input.len() <= DATA_PREFIX) && input.len() < len + 9 {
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
        if let Some(f) = &frame {
            self.partial = None;
            self.next_header = self.pos == self.end
                && (1..=16).contains(&f.len)
                && f.flags & 1 == 0
                && matches!(f.payload, frame::Payload::Data(_));
        }
        Ok(frame)
    }

    fn send(&mut self, ty: u8, flags: u8, id: u32, data: &[u8]) {
        output::send(&mut self.codec, &mut self.selected, ty, flags, id, data);
    }

    fn control(&mut self, streams: &mut Streams) -> bool {
        let Some(action) = routes::dequeue(&mut self.controls) else {
            return false;
        };
        self.send_control(streams, action);
        true
    }

    fn send_control(&mut self, streams: &mut Streams, action: Action<'static>) {
        match action {
            Action::Ack => self.send(4, 1, 0, &[]),
            Action::Pong(bytes) => self.send(6, 1, 0, &bytes),
            Action::Reset(id, error) => self.send(3, 0, id, &(error as u32).to_be_bytes()),
            _ => unreachable!(),
        }
        streams.control_sent();
    }

    fn pending(&self) -> usize {
        output::pending(&self.codec, &self.payload)
    }

    fn attempt(
        &mut self,
        cx: &mut Context<'_>,
    ) -> (Result<Option<usize>, ()>, output::Chain<mail::Command>) {
        output::attempt(
            &mut self.codec,
            &mut self.payload,
            &mut Writer(&mut self.io, &mut self.state, cx),
        )
    }

    // One transport attempt. Never retry Pending in a loop or infer progress from readiness.
    fn write(
        &mut self,
        cx: &mut Context<'_>,
        streams: &mut Streams,
    ) -> Result<Option<output::Chain<mail::Command>>, Error> {
        if self.pending() == 0 {
            return Ok(None);
        }
        streams.written(0, true);
        let (result, done) = self.attempt(cx);
        match result {
            Ok(None) => Ok(None),
            Ok(Some(0)) | Err(()) => Err(Error::Cancel),
            Ok(Some(n)) => {
                self.dirty = true;
                streams.written(n as u32, true);
                if self.initial && self.pending() == 0 {
                    self.initial = false;
                    streams.settings_written();
                }
                Ok(Some(done))
            }
        }
    }

    fn flush(
        &mut self,
        cx: &mut Context<'_>,
        streams: &mut Streams,
        more: bool,
    ) -> Result<(), Error> {
        let pending = self.pending();
        if self.dirty
            && !output::flush(
                &mut Writer(&mut self.io, &mut self.state, cx),
                self.selected,
                pending,
                &mut self.flushed,
                &mut self.dirty,
            )
            .map_err(|()| Error::Cancel)?
        {
            return Ok(());
        }
        streams.written(0, pending != 0 || more || !self.controls.is_empty());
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
            poll_fn(|cx| poll_read_some(&mut self.io, &mut self.state, cx, &mut self.buf)).await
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
            let _ = self.attempt(cx);
            let _ = self.io.poll_flush(&mut self.state, cx);
        }
    }
}
