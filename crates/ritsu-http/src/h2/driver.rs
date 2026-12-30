use super::{mail::*, slot::Slot, *};
use crate::{transport::guarded, BodyRate, ServeConfig, ServerConfig};
use ritsu::{
    runtime::{AbortHandle, JoinSet, Spawner},
    sync::CancellationToken,
    time::{Clock, Monotonic},
};
use ritsu_http_proto::h2::{
    frame::Payload,
    streams::{Fields, Key, Pace, Request, PACE},
};
use std::{future::Future, pin::pin, sync::Arc, time::Duration};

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

type Stream = routes::Row<Arc<Mail>, Request, AbortHandle, Command>;
impl Stream {
    fn select<S>(
        &mut self,
        wire: &mut Wire<S>,
        streams: &mut Streams,
        gather: bool,
    ) -> Option<bool> {
        credit::select(
            &mut wire.codec,
            &mut wire.payload,
            &mut wire.selected,
            streams,
            (self.key, gather),
            &mut self.command,
            &mut self.offset,
            &mut self.receipt,
        )
    }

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
impl<M: routes::Shutdown<H>, R, H, C> Drop for routes::Row<M, R, H, C> {
    fn drop(&mut self) {
        self.mail.shutdown(&mut self.child);
    }
}
impl routes::Shutdown<AbortHandle> for Arc<Mail> {
    fn shutdown(&self, child: &mut Option<AbortHandle>) {
        self.close();
        if let Some(handle) = child.take() {
            handle.abort();
        }
    }
}

pub(crate) struct Driver<S> {
    pub(super) wire: Wire<S>,
    streams: Streams,
    pace: (Pace, Pace),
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
            pace: (PACE, PACE),
            live: VecDeque::new(),
            tasks: spawner.join_set(),
            goaway: None,
            stopped: false,
            alternate: false,
            return_credit: false,
            frames: 0,
        })
    }
    /// Take the limits that mean the same as on HTTP/1.1. The others are fixed.
    pub(super) fn configure(&mut self, config: &ServerConfig) {
        // Less than one tick would expire before the first poll.
        let ticks = |d: Duration| d.as_millis().clamp(1, u64::MAX as u128) as u64;
        let pace = |stall, rate: Option<BodyRate>| Pace {
            stall: ticks(stall),
            grace: rate.map_or(0, |r| ticks(r.grace)),
            rate: rate.map_or(0, |r| r.bytes_per_second),
        };
        self.wire.patience = ticks(config.idle_timeout);
        self.pace = (
            pace(config.body_timeout, config.min_body_rate),
            pace(config.write_timeout, config.min_response_rate),
        );
    }
    #[cfg(test)]
    pub(super) fn stream_address(&self, id: u32) -> usize {
        let stream = self.live.iter().find(|s| s.key.id() == id).unwrap();
        std::ptr::from_ref(stream).addr()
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
        routes::stop(&mut self.streams, &mut self.stopped, &mut self.goaway);
    }
    fn reset(&mut self, id: u32, error: Error) {
        if error == Error::Refused && (self.wire.initial || self.wire.codec.awaiting_ack()) {
            self.stop();
        }
        routes::reset_row(&mut self.live, id, false);
        self.wire.controls.push_back(Action::Reset(id, error));
    }
    fn input(&mut self, cx: &mut Context<'_>, now: u64) -> Result<(), Error> {
        // Read a window remainder now, but keep the collection turn before a
        // large payload so consumed credit can go out before the next stall.
        if self.wire.pos == 0 && self.wire.end == 9 && self.wire.incoming.is_none() {
            if let Some((stream, flags, len)) = self.wire.codec.data_header(&self.wire.buf[..9]) {
                if (1..PAGE / 2).contains(&len) {
                    self.wire.incoming = Some((stream, flags, len, 0));
                    self.wire.pos = 9;
                }
            }
        }
        let mut header = [0; 9];
        let ahead = self.wire.read_into(cx, now, &mut header)?;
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
                Action::None if let Some(id) = reset => {
                    // The protocol can retire the ID at selection, before the terminal flush.
                    routes::reset_row(&mut self.live, id, true);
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
                    let command = request.is_none().then(|| Command::fixed(b"\x08\x03501"));
                    routes::admit(
                        &mut self.live,
                        Stream {
                            key,
                            mail,
                            request,
                            child: None,
                            command,
                            offset: 0,
                            receipt: None,
                            finished: false,
                            draining: false,
                            expires: now + 300000,
                        },
                    );
                    self.wire.idle = None;
                }
                Action::Data(key, _, _) | Action::Trailers(key) => {
                    let i = routes::keyed(&self.live, key).unwrap();
                    let s = &mut self.live[i];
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
                Action::Cancelled(key, _) => {
                    if let Some(i) = routes::keyed(&self.live, key) {
                        routes::retire_row(&mut self.live, i);
                    }
                }
                Action::Reset(id, e) => self.reset(id, e),
            }
        }
        if ahead != 0 {
            // Keep collection before decoding the next frame, even on reset.
            self.wire.buf[..ahead].copy_from_slice(&header[..ahead]);
            self.wire.pos = 0;
            self.wire.end = ahead;
            self.wire.next_header = false;
            self.wire.partial = Some(now);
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
                wait_for_page: Default::default(),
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
        if let Some(i) = routes::keyed(&self.live, key) {
            let s = &mut self.live[i];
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
            let closed =
                matches!(state.slot, Slot::Closed) || now >= s.expires || (returned && s.finished);
            // A queued or selected 100 Continue still needs a final response.
            if !closed && returned && !state.started && matches!(state.slot, Slot::Empty) {
                state
                    .slot
                    .publish(Command::fixed(b"\x8e"))
                    .map_err(|_| FULL)?;
            }
            let load = !closed
                && s.command.is_none()
                && s.offset == 0
                && s.receipt.is_none()
                && !s.finished;
            let next = load.then(|| state.take_command(output::held(&self.wire.payload, key.id())));
            drop(state);
            if let Some(next) = next {
                s.load(&mut self.streams, next)?;
            }
            if closed {
                if let Action::Reset(id, e) = self.streams.cancel(key)? {
                    self.wire.controls.push_back(Action::Reset(id, e));
                }
                routes::retire_row(&mut self.live, i);
            } else {
                i += 1;
            }
        }
        Ok(())
    }
    fn select(&mut self, remaining: &mut usize) -> Result<bool, Error> {
        *remaining -= 1;
        match routes::first(
            &mut self.goaway,
            &mut self.alternate,
            &mut self.wire.controls,
        ) {
            routes::First::GoAway(last) => {
                self.wire.goaway(last, Error::NoError);
                return Ok(true);
            }
            routes::First::Control(action) => {
                self.wire.send_control(&mut self.streams, action);
                return Ok(true);
            }
            routes::First::Data => (),
        }
        if credit::grant(
            &mut self.wire.codec,
            &mut self.wire.selected,
            &mut self.streams,
            None,
            std::mem::take(&mut self.return_credit),
        ) {
            return Ok(true);
        }
        for _ in 0..self.live.len() {
            self.live.rotate_left(1);
            let siblings = self.live.len() > 1;
            let s = self.live.front_mut().unwrap();
            let key = s.key;
            if credit::grant(
                &mut self.wire.codec,
                &mut self.wire.selected,
                &mut self.streams,
                Some(key),
                s.draining,
            ) {
                return Ok(true);
            }
            let Some(cmd) = &s.command else { continue };
            // End the small-frame batch before the next stream's bulk turn.
            if siblings
                && !cmd.headers
                && cmd.bytes.len() >= 256
                && !self.wire.codec.pending().is_empty()
                && self.streams.writable(key) >= 256
            {
                self.live.rotate_right(1);
                return Ok(false);
            }
            let Some(mut terminal) = s.select(&mut self.wire, &mut self.streams, false) else {
                continue;
            };
            if s.command.is_none() && s.offset == 0 {
                // Rotate after at most head, piece and finish even if a producer refills.
                let stop = remaining.saturating_sub(2);
                while !terminal {
                    let next = s
                        .mail
                        .lock()
                        .take_command(output::held(&self.wire.payload, key.id()));
                    s.load(&mut self.streams, next)?;
                    let Some(next) = &s.command else { break };
                    let len = next.bytes.len() as u32;
                    if *remaining == stop
                        || next.headers
                        || (len >= 256 && siblings)
                        || self.wire.payload.first.is_some()
                    {
                        break;
                    }
                    let Some(end) = s.select(&mut self.wire, &mut self.streams, true) else {
                        break;
                    };
                    terminal = end;
                    *remaining -= 1;
                }
            }
            return Ok(true);
        }
        Ok(self.wire.control(&mut self.streams))
    }
    // Give the next ready stream the second frame, including a second lap
    // of the same stream. Do not bypass a smaller frame to make a pair.
    fn pair(&mut self, remaining: &mut usize) {
        let n = self.live.len();
        for step in 1..=n {
            let s = &mut self.live[step % n];
            let Some(cmd) = &s.command else { continue };
            if !cmd.headers && !cmd.bytes.is_empty() && self.streams.writable(s.key) == 0 {
                continue;
            }
            if s.select(&mut self.wire, &mut self.streams, false).is_some() {
                *remaining -= 1;
                self.live.rotate_left(step);
            }
            break;
        }
    }

    fn written(&mut self, done: output::Chain<Command>) -> Result<(), Error> {
        let mut first = output::finish(done.first);
        let mut second = output::finish(done.second);
        // Both pages completed in one call: return their space under one lock.
        if let (Some((a, n, None)), Some((b, m, None))) = (&first, &mut second) {
            if a == b {
                *m += n;
                first = None;
            }
        }
        for (id, len, resume) in [first, second].into_iter().flatten() {
            let whole = resume.is_none();
            let Some(i) = routes::written(&mut self.live, id, resume) else {
                continue;
            };
            if whole {
                let s = &mut self.live[i];
                let (next, waiting) = s.mail.lock().written(len, s.receipt.is_some());
                s.load(&mut self.streams, (next, false))?;
                if waiting {
                    s.mail.changed.notify_one();
                }
            }
        }
        Ok(())
    }

    fn receipts(&mut self) -> Result<(), Error> {
        let mut i = 0;
        while i < self.live.len() {
            let s = &mut self.live[i];
            if let Some(mail) = routes::claim(s, self.wire.flushed) {
                let returned = {
                    let mut state = mail.lock();
                    state.slot.flush();
                    state.discard();
                    state.returned
                };
                mail.changed.notify_one();
                if let Action::Reset(id, e) = self.streams.cancel(s.key)? {
                    self.wire.controls.push_back(Action::Reset(id, e));
                }
                // Built-in replies (including CONNECT's 501) have no child to wake us.
                if s.child.is_none() && returned {
                    routes::retire_row(&mut self.live, i);
                    continue;
                }
                // Keep the abort right and the receipt until return and join.
                s.finished = true;
            }
            i += 1;
        }
        Ok(())
    }
    // Single-step replays inspect the consumed page before the next read.
    #[cfg(test)]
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
        Ok(self.step(cx, now, handler)? || self.wire.end != 0)
    }

    fn step<H, F>(
        &mut self,
        cx: &mut Context<'_>,
        now: u64,
        handler: &Arc<H>,
    ) -> Result<bool, Error>
    where
        H: Fn(Endpoint) -> F + Send + Sync + 'static,
        F: Future<Output = Result<(), ()>> + Send + 'static,
    {
        while let Action::Reset(id, e) = self.streams.tick_with(now, self.pace.0, self.pace.1)? {
            self.reset(id, e);
        }
        self.input(cx, now)?;
        if self.wire.pos == self.wire.end {
            self.launch(handler)?;
        }
        self.collect(now)?;
        let mut again = false;
        let mut bytes = 0;
        let mut remaining = 32;
        while remaining != 0 {
            if output::begin(&self.wire.codec, &self.wire.payload) {
                if !self.select(&mut remaining)? {
                    break;
                }
                // Leave space for a head; select checks each DATA size before debit.
                while remaining != 0
                    && self.live.len() > 1
                    && self.wire.controls.is_empty()
                    && output::gather(&self.wire.codec, &self.wire.payload, PAGE - CHUNK)
                {
                    if !self.select(&mut remaining)? {
                        break;
                    }
                }
                if remaining != 0
                    && self.wire.controls.is_empty()
                    && self.wire.payload.first.is_some()
                {
                    self.pair(&mut remaining);
                }
            } else {
                remaining -= 1;
            }
            bytes += self.wire.pending();
            let Some(done) = self.wire.write(cx, &mut self.streams)? else {
                break;
            };
            self.written(done)?;
            // Leave room for a full codec prefix and two pages in the 96 KiB turn.
            if bytes > 96 * 1024 - 3 * (PAGE + 9) || remaining == 0 || self.wire.pending() != 0 {
                again = true;
                break;
            }
        }
        let more = (again || self.wire.end != 0) && self.live.iter().any(|s| s.command.is_some());
        self.wire.flush(cx, &mut self.streams, more)?;
        let controls = self.wire.controls.len();
        self.receipts()?;
        if self.budget.relieved() {
            for s in &self.live {
                s.mail.changed.notify_one();
            }
        }
        if self.live.is_empty() {
            self.wire.idle.get_or_insert(now);
        }
        Ok(again || more || self.wire.pos != self.wire.end || self.wire.controls.len() != controls)
    }

    // As on HTTP/1.1, a client may leave when nothing is owed to it.
    fn settled(&mut self) -> bool {
        let codec = std::mem::replace(&mut self.wire.codec, Codec::new());
        let whole = self.wire.incoming.is_none()
            && self.wire.pos == self.wire.end
            && codec.finish().is_ok();
        self.live.iter().all(|s| s.finished) && (whole || !self.wire.heard)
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
        self.configure(&config.connection);
        let mut grace = None;
        let mut clean = false;
        let mut timer = pin!(None);
        let mut alarm = 0;
        let mut listener: Option<std::task::Waker> = None;
        let mut reaped = false;
        let result = {
            let mut shutdown = pin!(stop.cancelled());
            let mut abort = pin!(config.abort.cancelled());
            loop {
                let now = clock.ticks();
                if stop.is_cancelled() && grace.is_none() {
                    self.stop();
                    grace = Some(now.saturating_add(config.grace.as_millis() as u64));
                }
                if routes::expired(now, grace, config.abort.is_cancelled()) {
                    break Err(Error::Cancel);
                }
                let turn = poll_fn(|cx| {
                    if self.step(cx, now, &handler)? {
                        return Poll::Ready(Ok(true));
                    }
                    // Rearm once after a drained page. Two reads fit the 256 KiB
                    // quota (32 input + 128 decode + 96 output); never decode twice.
                    if self.wire.end != 0 && !self.stopped {
                        self.wire.read(cx, now)?;
                        if self.wire.end != 0 {
                            // The frame deadline starts at receipt, not next poll.
                            self.wire.partial.get_or_insert(now);
                        }
                    }
                    Poll::Ready(Ok(self.wire.end != 0))
                })
                .await;
                let again = match turn {
                    Ok(a) => a,
                    Err(e) => {
                        poll_fn(|cx| {
                            self.wire.fail(cx, self.streams.stop(), e);
                            Poll::Ready(())
                        })
                        .await;
                        clean = e == Error::NoError || (e == Error::Cancel && self.settled());
                        break Err(e);
                    }
                };
                if self.stopped
                    && self.live.is_empty()
                    && self.tasks.is_empty()
                    && self.goaway.is_none()
                    && self.wire.controls.is_empty()
                    && !self.wire.dirty
                    && self.wire.pending() == 0
                {
                    break Ok(());
                }
                // At most two completions and one input/output turn per poll.
                if std::mem::take(&mut reaped) && !self.tasks.is_empty() {
                    ritsu::coop::yield_now().await;
                    continue;
                }
                let due = (now + 1000)
                    .min(self.wire.deadline())
                    .min(grace.unwrap_or(u64::MAX));
                // Keep an earlier alarm: every wake rechecks the actual deadlines.
                if now >= alarm || due < alarm {
                    timer.set(Some(clock.until(due)));
                    alarm = due;
                    listener = None;
                }
                let (joined, resumed) = {
                    let mut ready = pin!(self.budget.ready.notified());
                    let children = !self.tasks.is_empty();
                    let mut join = pin!(self.tasks.join_next());
                    // Keep all registrations alive across Pending. Any wake (including I/O) starts a turn.
                    let mut armed = false;
                    poll_fn(|cx| {
                        // Consume the selected permit before collecting, even if
                        // endpoint return and task completion woke us together.
                        let notified = !again && ready.as_mut().poll(cx).is_ready();
                        if children {
                            if let Poll::Ready(Some((_, result))) = join.as_mut().poll(cx) {
                                return Poll::Ready((Some(result), armed));
                            }
                        }
                        if armed || again || notified {
                            return Poll::Ready((None, armed));
                        }
                        armed = true;
                        if listener.as_ref().is_none_or(|w| !w.will_wake(cx.waker())) {
                            if timer.as_mut().as_pin_mut().unwrap().poll(cx).is_ready() {
                                return Poll::Ready((None, false));
                            }
                            // Cancellation is sticky and checked every turn. Keep both
                            // tickets until teardown; refresh them with the timer waker.
                            #[cfg(test)]
                            self.budget
                                .cancel_checks
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if abort.as_mut().poll(cx).is_ready()
                                || (grace.is_none() && shutdown.as_mut().poll(cx).is_ready())
                            {
                                return Poll::Ready((None, false));
                            }
                            listener = Some(cx.waker().clone());
                        }
                        Poll::Pending
                    })
                    .await
                };
                if let Some(result) = joined {
                    reaped = resumed;
                    if let Ok(key) = result {
                        self.joined(key);
                    }
                    // Match the two possible admissions per turn without waiting for a sibling.
                    let next =
                        poll_fn(|cx| Poll::Ready(pin!(self.tasks.join_next()).poll(cx))).await;
                    if let Poll::Ready(Some((_, Ok(key)))) = next {
                        self.joined(key);
                    }
                }
                if !resumed {
                    ritsu::coop::yield_now().await;
                }
            }
        };
        timer.set(None);
        routes::teardown(&mut self.live);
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
        (if clean { Ok(()) } else { result }, self.tasks.len())
    }
}
