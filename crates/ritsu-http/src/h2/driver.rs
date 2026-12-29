use super::{mail::*, slot::Slot, *};
use crate::{transport::guarded, ServeConfig};
use ritsu::{
    runtime::{AbortHandle, JoinSet, Spawner},
    sync::CancellationToken,
    time::{Clock, Monotonic},
};
use ritsu_http_proto::h2::{
    frame::Payload,
    streams::{Fields, Key, Request},
};
use std::{future::Future, pin::pin, sync::Arc};

// The replay clock counts milliseconds here, not the nanoseconds of time::Clock.
pub(crate) trait Millis {
    fn ticks(&self) -> u64;
    fn until(&self, due: u64) -> impl Future + Send;
}
impl Millis for Monotonic {
    fn ticks(&self) -> u64 {
        self.now().as_millis() as u64
    }
    fn until(&self, due: u64) -> impl Future + Send {
        self.sleep_until(std::time::Duration::from_millis(due))
    }
}
#[cfg(test)]
impl Millis for ritsu::sim::Clock {
    fn ticks(&self) -> u64 {
        self.now()
    }
    fn until(&self, due: u64) -> impl Future + Send {
        self.sleep_until(due)
    }
}

struct Stream {
    key: Key,
    mail: Arc<Mail>,
    request: Option<Request>,
    child: Option<AbortHandle>,
    command: Option<Command>,
    offset: usize,
    receipt: Option<u64>,
    started: bool,
    finished: bool,
    draining: bool,
    expires: u64,
}
impl Stream {
    fn load(
        &mut self,
        streams: &mut Streams,
        (command, waiting): (Option<Command>, bool),
    ) -> Result<(), Error> {
        if let Some(cmd) = command {
            if !cmd.headers && !streams.queue(self.key, cmd.bytes.len() as u32) {
                return Err(FULL);
            }
            if waiting {
                self.mail.changed.notify_one();
            }
            self.command = Some(cmd);
        }
        Ok(())
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.mail.close();
        if let Some(handle) = self.child.take() {
            handle.abort();
        }
    }
}

pub(crate) struct Driver<S> {
    pub(super) wire: Wire<S>,
    streams: Streams,
    live: VecDeque<Stream>,
    pub tasks: JoinSet<Key>,
    goaway: Option<u32>,
    stopped: bool,
    alternate: bool,
    return_credit: bool,
    pub frames: usize,
    pub(super) budget: Arc<Budget>,
}
impl<S: PollRead + PollWrite> Driver<S> {
    pub fn new(io: S, spawner: Spawner, server: Arc<Server>, epoch: u64) -> Option<Self> {
        let budget = Budget::new(server)?;
        let mut streams = Streams::new(epoch);
        streams.written(0, true);
        Some(Self {
            wire: Wire::new(io),
            budget,
            streams,
            live: VecDeque::new(),
            tasks: spawner.join_set(),
            goaway: None,
            stopped: false,
            alternate: false,
            return_credit: false,
            frames: 0,
        })
    }
    #[cfg(test)]
    pub(super) fn queued_data(&self) -> usize {
        self.live
            .iter()
            .filter_map(|s| s.command.as_ref().filter(|c| !c.headers))
            .map(|c| c.bytes.len())
            .sum()
    }
    fn stop(&mut self) {
        if !self.stopped {
            self.stopped = true;
            self.goaway = Some(self.streams.stop());
        }
    }
    fn reset(&mut self, id: u32, error: Error) {
        if error == Error::Refused && (self.wire.initial || self.wire.codec.awaiting_ack()) {
            self.stop();
        }
        self.live.retain(|s| s.key.id() != id);
        self.wire.controls.push_back(Action::Reset(id, error));
    }
    fn input(&mut self, cx: &mut Context<'_>, now: u64) -> Result<(), Error> {
        self.wire.read(cx, now)?;
        let mut blocks = 0;
        self.frames = 0;
        // 16 KiB read, two 64 KiB decodes, leaving room for 96 KiB of writes.
        while self.frames < 32 && blocks < 2 {
            let direct = self.wire.incoming.is_some();
            let Some(f) = self.wire.next(now)? else { break };
            self.frames += 1;
            let complete = matches!(f.payload, Payload::Headers(_) | Payload::Continuation(_))
                && f.flags & 4 != 0;
            blocks += usize::from(complete);
            let mut charge = if complete
                && !self.stopped
                // Streams counts open IDs. Driver records also retain receipts until join.
                && self.tasks.len() + self.live.iter().filter(|s| s.request.is_some()).count() < 127
            {
                self.budget.reserve(HEAD, false)
            } else {
                None
            };
            let reset = matches!(f.payload, Payload::Reset(_)).then_some(f.stream);
            let data = matches!(f.payload, Payload::Data(_));
            let (action, fields) = self.streams.receive(f, charge.is_some())?;
            match action {
                Action::None if reset.is_some() => {
                    // The protocol can retire the ID at selection, before the terminal flush.
                    self.live
                        .retain(|s| Some(s.key.id()) != reset || s.receipt.is_none());
                }
                // A closed stream has no reader to trigger a later release.
                Action::None if data => self.return_credit = true,
                Action::None | Action::GoAway(..) => (),
                Action::Pong(b) => self.wire.controls.push_back(Action::Pong(b)),
                Action::Ack => self.wire.controls.push_back(Action::Ack),
                Action::Open(key, _) | Action::NotImplemented(key) => {
                    let mut request = match fields {
                        Some(Fields::Head(r)) => Some(r),
                        _ => None,
                    };
                    let mail = Mail::new(
                        charge.take().unwrap(),
                        request.as_mut(),
                        matches!(action, Action::Open(_, true)),
                    );
                    let command = if request.is_none() {
                        Some(
                            Command::new(&self.budget, true, true, b"\x08\x03501")
                                .map_err(|_| FULL)?,
                        )
                    } else {
                        None
                    };
                    self.live.push_back(Stream {
                        key,
                        mail,
                        request,
                        child: None,
                        command,
                        offset: 0,
                        receipt: None,
                        started: false,
                        finished: false,
                        draining: false,
                        expires: now + 300000,
                    });
                    self.wire.idle = None;
                }
                Action::Data(key, _, _) | Action::Trailers(key) => {
                    let s = self.live.iter_mut().find(|s| s.key == key).unwrap();
                    let mut state = s.mail.lock();
                    if let Action::Data(_, b, end) = action {
                        // After a stall, flush both releases until the peer resumes (D14).
                        s.draining = self.streams.grant_due(Some(key));
                        let len = b.len();
                        let stored = if direct && state.needs_page() {
                            state.install(&self.budget, &mut self.wire.buf, len, end)
                        } else {
                            state.push(&self.budget, b, end)
                        };
                        if stored.is_err() {
                            self.return_credit = true;
                            drop(state);
                            if let Action::Reset(id, e) = self.streams.discard_data(key)? {
                                self.reset(id, e);
                            }
                            continue;
                        }
                    } else if let Some(Fields::Trailers(t)) = fields {
                        state.trailers = Some(t);
                        state.eof = true;
                    }
                    drop(state);
                    s.mail.changed.notify_one();
                }
                Action::Cancelled(key, _) => self.live.retain(|s| s.key != key),
                Action::Reset(id, e) => self.reset(id, e),
            }
        }
        Ok(())
    }
    fn launch<H, F>(&mut self, handler: &Arc<H>) -> Result<(), Error>
    where
        H: Fn(Endpoint) -> F + Send + Sync + 'static,
        F: Future<Output = Result<(), ()>> + Send + 'static,
    {
        let mut refused = false;
        for s in &mut self.live {
            let Some(request) = s.request.take() else {
                continue;
            };
            let key = s.key;
            let handler = handler.clone();
            let mail = s.mail.clone();
            let endpoint = Endpoint {
                request,
                mail: mail.clone(),
                started: false,
            };
            let task = self.tasks.spawn(async move {
                if guarded(|| async move { handler(endpoint).await }).await != Some(Ok(())) {
                    mail.lock().returned = true;
                    mail.signal();
                }
                key
            });
            match task {
                Ok(task) => s.child = self.tasks.abort_handle(task),
                Err(_) => {
                    refused = true;
                    s.mail.close();
                    s.mail.revisit();
                    if let Action::Reset(id, _) = self.streams.cancel(key)? {
                        self.wire
                            .controls
                            .push_back(Action::Reset(id, Error::Refused));
                    }
                }
            }
        }
        if refused && (self.wire.initial || self.wire.codec.awaiting_ack()) {
            self.stop();
        }
        Ok(())
    }
    pub(super) fn joined(&mut self, key: Key) {
        if let Some(s) = self.live.iter_mut().find(|s| s.key == key) {
            s.child = None;
            s.mail.revisit();
        }
    }
    // Consumption and close remain visible even with a full response queue.
    fn collect(&mut self, now: u64) -> Result<(), Error> {
        self.budget.begin_collect();
        let mut i = 0;
        while i < self.live.len() {
            let s = &mut self.live[i];
            if now < s.expires && !s.mail.take_dirty() {
                i += 1;
                continue;
            }
            let key = s.key;
            let mut state = s.mail.lock();
            if self.streams.consume(key, state.through) != 0 && s.draining {
                self.return_credit = true;
            }
            let returned = s.child.is_none() && state.returned;
            let closed = matches!(state.slot, Slot::Closed)
                || now >= s.expires
                || (returned
                    && (s.finished || (s.started && s.receipt.is_none() && s.command.is_none())));
            let missing = returned && !s.started && s.command.is_none();
            let load = !closed && s.command.is_none() && s.receipt.is_none() && !s.finished;
            let next = load.then(|| state.take_command());
            drop(state);
            if let Some(next) = next {
                s.load(&mut self.streams, next)?;
                if missing && s.command.is_none() {
                    s.command =
                        Some(Command::new(&self.budget, true, true, b"\x8e").map_err(|_| FULL)?);
                }
            }
            if closed {
                if let Action::Reset(id, e) = self.streams.cancel(key)? {
                    self.wire.controls.push_back(Action::Reset(id, e));
                }
                self.live.remove(i);
            } else {
                i += 1;
            }
        }
        Ok(())
    }
    fn select(&mut self, remaining: &mut usize) -> Result<bool, Error> {
        *remaining -= 1;
        if let Some(last) = self.goaway.take() {
            self.wire.goaway(last, Error::NoError);
            return Ok(true);
        }
        if !self.alternate && self.wire.control(&mut self.streams) {
            self.alternate = true;
            return Ok(true);
        }
        self.alternate = false;
        if std::mem::take(&mut self.return_credit) || self.streams.grant_due(None) {
            let n = self.streams.grant(None);
            if n != 0 {
                self.wire.send(8, 0, 0, &n.to_be_bytes());
                return Ok(true);
            }
        }
        for _ in 0..self.live.len() {
            self.live.rotate_left(1);
            let s = self.live.front_mut().unwrap();
            let key = s.key;
            if s.draining || self.streams.grant_due(Some(key)) {
                let grant = self.streams.grant(Some(key));
                if grant != 0 {
                    self.wire.send(8, 0, key.id(), &grant.to_be_bytes());
                    return Ok(true);
                }
            }
            let Some(cmd) = &s.command else { continue };
            let n = if cmd.headers {
                cmd.bytes.len()
            } else {
                self.streams.writable(key) as usize
            };
            // Streaming responses can finish with empty DATA even at zero credit.
            let done = s.offset + n == cmd.bytes.len();
            let chain = done && !cmd.headers && n >= 256;
            if (n == 0 && !(cmd.end && cmd.bytes.is_empty()))
                || (chain && self.wire.pending() != 0)
                || self.wire.pending() + n > PAGE
            {
                continue;
            }
            let end = done && cmd.end;
            if !cmd.headers || end {
                assert!(self
                    .streams
                    .commit(key, if cmd.headers { 0 } else { n as u32 }, end));
            }
            // Only a complete suffix can move: a window split still needs its owner.
            if chain {
                self.wire
                    .data(key.id(), s.command.take().unwrap(), s.offset);
            } else {
                self.wire.send(
                    u8::from(cmd.headers),
                    4 * u8::from(cmd.headers) + u8::from(end),
                    key.id(),
                    &cmd.bytes[s.offset..s.offset + n],
                );
            }
            s.started = true;
            s.offset += n;
            if done {
                s.command = None;
                s.offset = 0;
                let mut terminal = end;
                // Rotate after at most head, piece and finish even if a producer refills.
                let stop = remaining.saturating_sub(2);
                while !terminal {
                    let next = s.mail.lock().take_command();
                    s.load(&mut self.streams, next)?;
                    let Some(next) = &s.command else { break };
                    let len = next.bytes.len() as u32;
                    if *remaining == stop
                        || next.headers
                        || len >= 256
                        || len > self.streams.writable(key)
                        || self.wire.payload.is_some()
                        || self.wire.pending() + next.bytes.len() > PAGE
                    {
                        break;
                    }
                    terminal = next.end;
                    assert!(self.streams.commit(key, len, terminal));
                    self.wire.send(0, u8::from(terminal), key.id(), &next.bytes);
                    *remaining -= 1;
                    s.command = None;
                }
                if terminal {
                    s.receipt = Some(self.wire.selected);
                }
            }
            return Ok(true);
        }
        Ok(self.wire.control(&mut self.streams))
    }
    fn receipts(&mut self) -> Result<(), Error> {
        let mut i = 0;
        while i < self.live.len() {
            let s = &mut self.live[i];
            if let Some(end) = s.receipt {
                if end <= self.wire.flushed {
                    s.receipt = None;
                    let returned = {
                        let mut state = s.mail.lock();
                        state.slot.flush();
                        state.discard();
                        state.returned
                    };
                    s.mail.changed.notify_one();
                    if let Action::Reset(id, e) = self.streams.cancel(s.key)? {
                        self.wire.controls.push_back(Action::Reset(id, e));
                    }
                    // Built-in replies (including CONNECT's 501) have no child to wake us.
                    if s.child.is_none() && returned {
                        self.live.remove(i);
                        continue;
                    }
                    // Keep the abort right and the receipt until return and join.
                    s.finished = true;
                }
            }
            i += 1;
        }
        Ok(())
    }
    pub fn turn<H, F>(
        &mut self,
        cx: &mut Context<'_>,
        now: u64,
        handler: &Arc<H>,
    ) -> Result<bool, Error>
    where
        H: Fn(Endpoint) -> F + Send + Sync + 'static,
        F: Future<Output = Result<(), ()>> + Send + 'static,
    {
        while let Action::Reset(id, e) = self.streams.tick(now)? {
            self.reset(id, e);
        }
        self.input(cx, now)?;
        if self.wire.pos == self.wire.end {
            self.launch(handler)?;
        }
        self.collect(now)?;
        // A successful read did not register a waiter, even if it ended mid-frame.
        let mut again = self.wire.end != 0;
        let mut bytes = 0;
        let mut remaining = 32;
        while remaining != 0 {
            if self.wire.pending() == 0 {
                if !self.select(&mut remaining)? {
                    break;
                }
                // Leave space for a head; select checks each DATA size before debit.
                while remaining != 0
                    && self.live.len() > 1
                    && self.wire.controls.is_empty()
                    && self.wire.payload.is_none()
                    && self.wire.pending() <= PAGE - CHUNK
                {
                    if !self.select(&mut remaining)? {
                        break;
                    }
                }
            } else {
                remaining -= 1;
            }
            bytes += self.wire.pending();
            if !self.wire.write(cx, &mut self.streams)? {
                break;
            }
            if bytes >= 80 * 1024 || remaining == 0 || self.wire.pending() != 0 {
                again = true;
                break;
            }
        }
        self.wire.flush(
            cx,
            &mut self.streams,
            again && self.live.iter().any(|s| s.command.is_some()),
        )?;
        let controls = self.wire.controls.len();
        self.receipts()?;
        if self.live.is_empty() {
            self.wire.idle.get_or_insert(now);
        }
        Ok(again || self.wire.controls.len() != controls)
    }

    pub async fn run<H, F>(
        mut self,
        clock: impl Millis,
        stop: CancellationToken,
        config: ServeConfig,
        handler: Arc<H>,
    ) -> (Result<(), Error>, usize)
    where
        H: Fn(Endpoint) -> F + Send + Sync + 'static,
        F: Future<Output = Result<(), ()>> + Send + 'static,
    {
        let mut grace = None;
        let result = loop {
            let now = clock.ticks();
            if stop.is_cancelled() && grace.is_none() {
                self.stop();
                grace = Some(now.saturating_add(config.grace.as_millis() as u64));
            }
            if config.abort.is_cancelled() || grace.is_some_and(|t| now >= t) {
                break Err(Error::Cancel);
            }
            let turn = poll_fn(|cx| Poll::Ready(self.turn(cx, now, &handler))).await;
            let again = match turn {
                Ok(a) => a,
                Err(e) => {
                    poll_fn(|cx| {
                        self.wire.fail(cx, self.streams.stop(), e);
                        Poll::Ready(())
                    })
                    .await;
                    break Err(e);
                }
            };
            if grace.is_some()
                && self.live.is_empty()
                && self.tasks.is_empty()
                && self.goaway.is_none()
                && self.wire.controls.is_empty()
                && !self.wire.dirty
                && self.wire.pending() == 0
            {
                break Ok(());
            }
            let due = (now + 1000)
                .min(self.wire.deadline())
                .min(grace.unwrap_or(u64::MAX));
            let joined = {
                let mut timer = pin!(clock.until(due));
                let mut shutdown = pin!(stop.cancelled());
                let mut abort = pin!(config.abort.cancelled());
                let mut ready = pin!(self.budget.ready.notified());
                let mut join = pin!(self.tasks.join_next());
                // Keep all registrations alive across Pending. Any wake (including I/O) starts a turn.
                let mut armed = false;
                poll_fn(|cx| {
                    // An empty set already returned Ready(None) on the first poll.
                    if armed {
                        return Poll::Ready(None);
                    }
                    if let Poll::Ready(Some((_, result))) = join.as_mut().poll(cx) {
                        return Poll::Ready(Some(result));
                    }
                    armed = true;
                    if again
                        || ready.as_mut().poll(cx).is_ready()
                        || timer.as_mut().poll(cx).is_ready()
                        || abort.as_mut().poll(cx).is_ready()
                        || (grace.is_none() && shutdown.as_mut().poll(cx).is_ready())
                    {
                        cx.waker().wake_by_ref()
                    }
                    Poll::Pending
                })
                .await
            };
            if let Some(result) = joined {
                if let Ok(key) = result {
                    self.joined(key);
                }
                // Match the two possible admissions per turn without waiting for a sibling.
                let next = poll_fn(|cx| Poll::Ready(pin!(self.tasks.join_next()).poll(cx))).await;
                if let Poll::Ready(Some((_, Ok(key)))) = next {
                    self.joined(key);
                }
                ritsu::coop::yield_now().await;
            }
        };
        self.live.clear();
        self.tasks.abort_all();
        // A peer that has left, or a scope that has run out of time, gets no more of it.
        if result != Err(Error::Cancel) {
            let limit = config.connection.drain_timeout.as_millis() as u64;
            let mut timer = pin!(clock.until(clock.ticks().saturating_add(limit)));
            let mut abort = pin!(config.abort.cancelled());
            let mut linger = pin!(self.wire.linger());
            poll_fn(|cx| {
                if timer.as_mut().poll(cx).is_ready() || abort.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(());
                }
                linger.as_mut().poll(cx)
            })
            .await;
        }
        drop(self.wire);
        let _ = ritsu::time::timeout(config.cleanup, async {
            while self.tasks.join_next().await.is_some() {}
        })
        .await;
        (result, self.tasks.len())
    }
}
