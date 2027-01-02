use super::{mail::*, *};
use crate::{transport::guarded_inline, BodyRate, ServeConfig, ServerConfig};
use ritsu::{
    runtime::{AbortHandle, JoinSet, Spawner},
    sync::CancellationToken,
    time::{Clock, Monotonic},
};
use ritsu_http_proto::h2::{
    frame::Payload,
    streams::{Fields, Key, Pace, Request, PACE},
};
use std::{future::Future, pin::pin, sync::Arc, task::Waker, time::Duration};

#[path = "header_limits.rs"]
mod header_limits;
pub(crate) use header_limits::HeaderPolicy;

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

/// The payload of the PING that times the round trip of a retiring connection.
const AGE_PING: [u8; 8] = *b"ritsuage";

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

type Stream = routes::Row<Arc<Mail>, Request, AbortHandle, Command>;

// Indices are stable from collection to receipts. A driver row can outlive
// its protocol slot, so the 100-stream limit is not a bound on indices.
#[derive(Default)]
struct Ready {
    bits: u128,
    extra: std::collections::BTreeSet<usize>,
    cursor: usize,
}

impl Ready {
    fn set(&mut self, i: usize, present: bool) {
        if i < 128 {
            if present {
                self.bits |= 1 << i;
            } else {
                self.bits &= !(1 << i);
            }
        } else if present {
            self.extra.insert(i);
        } else {
            self.extra.remove(&i);
        }
    }

    fn from(&self, i: usize) -> Option<usize> {
        if i < 128 {
            let bits = self.bits & (u128::MAX << i);
            if bits != 0 {
                return Some(bits.trailing_zeros() as usize);
            }
        }
        if self.extra.is_empty() {
            return None;
        }
        self.extra.range(i..).next().copied()
    }

    // One lap, starting just after the previous winner, including it last.
    fn next(&self, last: Option<usize>) -> Option<usize> {
        if let Some(i) = last.filter(|&i| i <= self.cursor) {
            return self.from(i + 1).filter(|&j| j <= self.cursor);
        }
        self.from(last.unwrap_or(self.cursor) + 1)
            .or_else(|| self.from(0).filter(|&j| j <= self.cursor))
    }
}

#[test]
fn ready_lap_matches_rotation_across_sparse_and_retiring_rows() {
    for n in [1, 2, 100, 128, 129, 301] {
        let mut ready = Ready::default();
        for i in 0..n {
            ready.set(i, true);
        }
        for i in (0..n).step_by(3) {
            ready.set(i, false);
        }
        for cursor in 0..n {
            ready.cursor = cursor;
            let mut last = None;
            for i in (cursor + 1..n).chain(0..=cursor).filter(|i| i % 3 != 0) {
                assert_eq!(ready.next(last), Some(i));
                last = Some(i);
            }
            assert_eq!(ready.next(last), None);
        }
    }
}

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
    header_timeout: u64,
    pub(crate) headers: Option<HeaderPolicy>,
    live: VecDeque<Stream>,
    pub tasks: JoinSet<Key>,
    goaway: Option<u32>,
    stopped: bool,
    age: routes::Age,
    pub(crate) requests_left: Option<u64>,
    ponged: bool,
    alternate: bool,
    return_credit: bool,
    retain_input_until: u64,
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
            header_timeout: 10_000,
            headers: None,
            live: VecDeque::new(),
            tasks: spawner.join_set(),
            goaway: None,
            stopped: false,
            age: routes::Age::Young(u64::MAX),
            requests_left: None,
            ponged: false,
            alternate: false,
            return_credit: false,
            retain_input_until: 0,
            frames: 0,
        })
    }
    /// Take the limits that mean the same as on HTTP/1.1. The others are fixed.
    pub(super) fn configure(&mut self, config: &ServerConfig) {
        // Less than one tick would expire before the first poll.
        let ticks = |d| millis(d).max(1);
        let pace = |stall, rate: Option<BodyRate>| Pace {
            stall: ticks(stall),
            grace: rate.map_or(0, |r| ticks(r.grace)),
            rate: rate.map_or(0, |r| r.bytes_per_second),
        };
        self.wire.patience = ticks(config.idle_timeout);
        self.header_timeout = ticks(config.header_timeout).min(10_000);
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
    /// The configured limit that these trailers exceed, if any.
    fn refused_trailers(
        headers: &Option<HeaderPolicy>,
        fields: &Option<Fields>,
    ) -> Option<ritsu_http_proto::ParseError> {
        match (fields, headers) {
            (Some(Fields::Trailers(t)), Some(policy)) => policy.fields(t, 0, true).err(),
            _ => None,
        }
    }

    /// Discard the stream without publishing its trailers.
    fn refuse_trailers(
        &mut self,
        key: Key,
        error: ritsu_http_proto::ParseError,
    ) -> Result<(), Error> {
        let i = routes::keyed(&self.live, key).unwrap();
        if let Some(policy) = &self.headers {
            (policy.rejected)(key.id(), Some(error));
        }
        self.return_credit = true;
        if let Action::Reset(id, e) = self.streams.discard_data(key)? {
            self.reset(id, e);
        } else {
            routes::retire_row(&mut self.live, i);
        }
        Ok(())
    }

    fn input(&mut self, cx: &mut Context<'_>, now: u64, batch: bool) -> Result<bool, Error> {
        if self
            .wire
            .idle
            .is_some_and(|idle| now >= idle.saturating_add(1000))
            && now >= self.retain_input_until
        {
            self.wire.relax_input();
        }
        self.frames = 0;
        let mut blocks = 0;
        let mut notify = false;
        let mut bytes = 0;
        let mut pages = 0;
        loop {
            // Two field decodes are allowed only with at most 32 KiB of input.
            let limit = if bytes <= PAGE { 2 } else { 1 };
            bytes += self.input_page(cx, now, &mut blocks, limit, &mut notify)?;
            pages += 1;
            if !batch
                || self.wire.end == 0
                || self.frames == 32
                || blocks != 0
                || pages == 12
                || bytes > 4 * PAGE
                || !(notify || self.wire.incoming.is_some() || self.wire.next_header)
            {
                break;
            }
        }
        if bytes != 0 {
            self.retain_input_until = now.saturating_add(1000);
        }
        if notify {
            for s in &mut self.live {
                if std::mem::take(&mut s.notify_input) {
                    s.mail.changed.notify_one();
                }
            }
        }
        // A bounded batch did not reach Pending; keep the read runnable.
        Ok(pages > 1 && self.wire.end != 0)
    }

    fn input_page(
        &mut self,
        cx: &mut Context<'_>,
        now: u64,
        blocks: &mut usize,
        limit: usize,
        notify: &mut bool,
    ) -> Result<usize, Error> {
        // If a short remainder was prefetched, collect its suffix and the
        // next header together. The normal direct path handles large frames.
        if self.wire.pos == 0
            && (9..=DATA_PREFIX).contains(&self.wire.end)
            && self.wire.incoming.is_none()
        {
            if let Some((stream, flags, len)) = self.wire.codec.data_header(&self.wire.buf[..9]) {
                let filled = self.wire.end - 9;
                if (filled + 1..PAGE / 2).contains(&len) {
                    self.wire.buf.copy_within(9..self.wire.end, 0);
                    self.wire.incoming = Some((stream, flags, len, filled));
                    self.wire.pos = self.wire.end;
                }
            }
        }
        let mut header = [0; 9];
        let read = self.wire.pos == self.wire.end;
        let ahead = self.wire.read_into(cx, now, &mut header)?;
        let bytes = if read { self.wire.end + ahead } else { 0 };
        while self.frames < 32 && *blocks < limit {
            let direct = self.wire.incoming.is_some() && self.wire.buf.len() == PAGE;
            let Some(f) = self.wire.next(now)? else { break };
            self.frames += 1;
            let complete = matches!(f.payload, Payload::Headers(_) | Payload::Continuation(_))
                && f.flags & 4 != 0;
            *blocks += usize::from(complete);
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
            self.ponged |=
                f.flags & 1 != 0 && matches!(f.payload, Payload::Ping(b) if b == AGE_PING);
            let stream = f.stream;
            let (action, fields) = self.streams.receive(f, charge.is_some()).inspect_err(|_| {
                if let Some(policy) = &self.headers {
                    if self.streams.decoded_budget_exhausted() {
                        (policy.rejected)(stream, None);
                    }
                }
            })?;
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
                    let (request, command) = if let Some(Fields::Head(r)) = fields {
                        let denied = self.headers.as_ref().and_then(|policy| {
                            let error = policy.head(&r).err()?;
                            (policy.rejected)(key.id(), Some(error));
                            Some(Command::fixed(
                                if error == ritsu_http_proto::ParseError::StartLineTooLong {
                                    b"\x08\x03414"
                                } else {
                                    b"\x08\x03431"
                                },
                            ))
                        });
                        if denied.is_some() {
                            (None, denied)
                        } else {
                            (Some(r), None)
                        }
                    } else {
                        (None, Some(Command::fixed(b"\x08\x03501")))
                    };
                    let mail = Mail::new(
                        charge.take().unwrap(),
                        request.as_ref(),
                        matches!(action, Action::Open(_, true)),
                    );
                    let admitted = request.is_some();
                    routes::admit(
                        &mut self.live,
                        routes::open(key, mail, request, command, now + 300000),
                    );
                    self.wire.idle = None;
                    if admitted {
                        if let Some(left) = &mut self.requests_left {
                            *left -= 1;
                            if *left == 0 {
                                self.stop();
                            }
                        }
                    }
                }
                Action::Trailers(key)
                    if let Some(error) = Self::refused_trailers(&self.headers, &fields) =>
                {
                    self.refuse_trailers(key, error)?;
                }
                Action::Data(key, _, _) | Action::Trailers(key) => {
                    let i = routes::keyed(&self.live, key).unwrap();
                    let s = &mut self.live[i];
                    let mut state = s.mail.lock();
                    if let Action::Data(_, b, end) = action {
                        // After a stall, flush both releases until the peer resumes (D14).
                        s.draining = self.streams.grant_due(Some(key));
                        s.check_grant |= s.draining;
                        let len = b.len();
                        let stored = if direct && (len >= PAGE / 2 || state.needs_page()) {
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
                    s.notify_input = true;
                    *notify = true;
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
        Ok(bytes)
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
                stream_id: key.id(),
                started: false,
                wait_for_page: Default::default(),
            };
            let task = self.tasks.spawn(async move {
                if guarded_inline(|| async move { handler(endpoint).await }).await != Some(Ok(())) {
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
                    routes::cancel(&mut self.streams, &mut self.wire.controls, key, true)?;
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
            routes::joined(s);
            s.mail.revisit();
        }
    }
    // Consumption and close remain visible even with a full response queue.
    fn collect(&mut self, now: u64) -> Result<Ready, Error> {
        let mut ready = Ready::default();
        self.budget.begin_collect();
        let mut i = 0;
        while i < self.live.len() {
            let s = &mut self.live[i];
            if now < s.expires && !s.mail.take_dirty() {
                if s.check_grant || s.command.is_some() {
                    ready.set(i, true);
                }
                i += 1;
                continue;
            }
            let key = s.key;
            let mut state = s.mail.lock();
            if self.streams.consume(key, state.through) != 0 {
                s.check_grant = true;
                self.return_credit |= s.draining;
            }
            let plan = routes::collect(s, &state.slot, now, state.returned, state.started);
            if plan.fallback {
                state
                    .slot
                    .publish(Command::fixed(b"\x8e"))
                    .map_err(|_| FULL)?;
            }
            let next = plan
                .load
                .then(|| state.take_command(output::held(&self.wire.payload, key.id())));
            drop(state);
            if let Some(next) = next {
                s.load(&mut self.streams, next)?;
            }
            if plan.close {
                routes::cancel(&mut self.streams, &mut self.wire.controls, key, false)?;
                routes::retire_row(&mut self.live, i);
            } else {
                if s.check_grant || s.command.is_some() {
                    ready.set(i, true);
                }
                i += 1;
            }
        }
        Ok(ready)
    }
    fn select(&mut self, remaining: &mut usize, ready: &mut Ready) -> Result<bool, Error> {
        *remaining -= 1;
        match routes::first(
            &mut self.goaway,
            &mut self.alternate,
            &mut self.wire.controls,
        ) {
            routes::First::GoAway(last) => {
                self.wire.goaway(last, Error::NoError);
                if last == routes::NOTICE {
                    self.wire.send(6, 0, 0, &AGE_PING);
                }
                return Ok(true);
            }
            routes::First::Control(action) => {
                self.wire.send_control(&mut self.streams, action);
                return Ok(true);
            }
            routes::First::Data => (),
        }
        let connection_grant = credit::grant(
            &mut self.wire.codec,
            &mut self.wire.selected,
            &mut self.streams,
            None,
            std::mem::take(&mut self.return_credit),
        );
        if connection_grant
            && (*remaining == 0 || self.goaway.is_some() || !self.wire.controls.is_empty())
        {
            return Ok(true);
        }
        let mut last = None;
        while let Some(i) = ready.next(last) {
            last = Some(i);
            let siblings = self.live.len() > 1;
            let s = &mut self.live[i];
            let key = s.key;
            if std::mem::take(&mut s.check_grant)
                && credit::grant(
                    &mut self.wire.codec,
                    &mut self.wire.selected,
                    &mut self.streams,
                    Some(key),
                    s.draining,
                )
            {
                if connection_grant {
                    *remaining -= 1;
                }
                ready.cursor = i;
                ready.set(i, s.command.is_some());
                return Ok(true);
            }
            // A stalled reader can reopen both windows in one write, without
            // selecting a response ahead of the next control turn.
            if connection_grant {
                continue;
            }
            let Some(cmd) = &s.command else {
                ready.set(i, false);
                continue;
            };
            // End the small-frame batch before the next stream's bulk turn.
            if siblings
                && !cmd.headers
                && cmd.bytes.len() >= 256
                && !self.wire.codec.pending().is_empty()
                && self.streams.writable(key) >= 256
            {
                ready.cursor = if i == 0 { self.live.len() - 1 } else { i - 1 };
                return Ok(false);
            }
            let Some(mut terminal) = s.select(&mut self.wire, &mut self.streams, false) else {
                // Windows cannot reopen before the next input turn. A full
                // batch, in contrast, can drain before the next selection.
                let cmd = s.command.as_ref().unwrap();
                if !cmd.headers && !cmd.bytes.is_empty() && self.streams.writable(key) == 0 {
                    ready.set(i, false);
                }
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
            ready.cursor = i;
            ready.set(i, s.command.is_some());
            return Ok(true);
        }
        Ok(connection_grant || self.wire.control(&mut self.streams))
    }
    // Give the next ready stream the second frame, including a second lap
    // of the same stream. Do not bypass a smaller frame to make a pair.
    fn pair(&mut self, remaining: &mut usize, ready: &mut Ready) {
        let mut last = None;
        while let Some(i) = ready.next(last) {
            last = Some(i);
            let s = &mut self.live[i];
            let Some(cmd) = &s.command else { continue };
            if !cmd.headers && !cmd.bytes.is_empty() && self.streams.writable(s.key) == 0 {
                continue;
            }
            if s.select(&mut self.wire, &mut self.streams, false).is_some() {
                *remaining -= 1;
                ready.cursor = i;
                ready.set(i, s.check_grant || s.command.is_some());
            }
            break;
        }
    }

    fn written(&mut self, done: output::Chain<Command>, ready: &mut Ready) -> Result<(), Error> {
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
            let s = &self.live[i];
            ready.set(i, s.check_grant || s.command.is_some());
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
                routes::cancel(&mut self.streams, &mut self.wire.controls, s.key, false)?;
                // Built-in replies (including CONNECT's 501) have no child to wake us.
                if routes::done(s, returned) {
                    routes::retire_row(&mut self.live, i);
                    continue;
                }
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
        Ok(self.step(cx, now, handler, false)? || self.wire.end != 0)
    }

    pub(super) fn step<H, F>(
        &mut self,
        cx: &mut Context<'_>,
        now: u64,
        handler: &Arc<H>,
        batch: bool,
    ) -> Result<bool, Error>
    where
        H: Fn(Endpoint) -> F + Send + Sync + 'static,
        F: Future<Output = Result<(), ()>> + Send + 'static,
    {
        if self.header_timeout < 10_000
            && now >= self.streams.field_block_deadline(self.header_timeout)
        {
            return Err(Error::EnhanceYourCalm);
        }
        while let Action::Reset(id, e) = self.streams.tick_with(now, self.pace.0, self.pace.1)? {
            self.reset(id, e);
        }
        let input_again = self.input(cx, now, batch)?;
        routes::retire(
            &mut self.age,
            &mut self.streams,
            &mut self.stopped,
            &mut self.goaway,
            now,
            std::mem::take(&mut self.ponged),
        );
        if self.wire.pos == self.wire.end {
            self.launch(handler)?;
        }
        let mut ready = self.collect(now)?;
        let mut again = false;
        let mut bytes = 0;
        let mut remaining = 32;
        while remaining != 0 {
            if output::begin(&self.wire.codec, &self.wire.payload) {
                if !self.select(&mut remaining, &mut ready)? {
                    break;
                }
                // Leave space for a head; select checks each DATA size before debit.
                while remaining != 0
                    && self.live.len() > 1
                    && self.wire.controls.is_empty()
                    && output::gather(&self.wire.codec, &self.wire.payload, PAGE - CHUNK)
                {
                    if !self.select(&mut remaining, &mut ready)? {
                        break;
                    }
                }
                if remaining != 0
                    && self.wire.controls.is_empty()
                    && self.wire.payload.first.is_some()
                {
                    self.pair(&mut remaining, &mut ready);
                }
            } else {
                remaining -= 1;
            }
            bytes += self.wire.pending();
            let Some(done) = self.wire.write(cx, &mut self.streams)? else {
                break;
            };
            self.written(done, &mut ready)?;
            // Leave room for a full codec prefix and two pages in the 96 KiB turn.
            if bytes > 96 * 1024 - 3 * (PAGE + 9) || remaining == 0 || self.wire.pending() != 0 {
                again = true;
                break;
            }
        }
        // Commit the cyclic order once, before any row can be retired.
        self.live.rotate_left(ready.cursor);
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
        Ok(input_again
            || again
            || more
            || self.wire.pos != self.wire.end
            || self.wire.controls.len() != controls)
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
        // The same age as on HTTP/1.1, from the start of the connection.
        let mut age = Some(millis(config.connection.max_connection_age));
        let mut grace = None;
        let mut clean = false;
        let mut timer = pin!(None);
        let mut alarm = 0;
        let mut listener: Option<std::task::Waker> = None;
        let mut reaped = false;
        let result = {
            let mut shutdown = pin!(stop.cancelled());
            let mut abort = pin!(config.abort.cancelled());
            let mut ready = pin!(None);
            loop {
                let now = clock.ticks();
                if stop.is_cancelled() && grace.is_none() {
                    self.stop();
                    grace = Some(now.saturating_add(millis(config.grace)));
                }
                if routes::expired(now, grace, config.abort.is_cancelled()) {
                    break Err(Error::Cancel);
                }
                if let Some(age) = age.take() {
                    self.age = routes::Age::Young(now.saturating_add(age));
                }
                let turn = poll_fn(|cx| {
                    if self.step(cx, now, &handler, true)? {
                        return Poll::Ready(Ok(true));
                    }
                    // Rearm once after a single-page turn. A multi-page batch
                    // reached Pending or asked for another turn itself.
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
                // Retired by age and every stream has ended: nothing is owed. What is still
                // unwritten answers the peer, which must not keep the connection with it.
                if matches!(self.age, routes::Age::Cut) && self.live.is_empty() {
                    let drain = millis(config.connection.drain_timeout);
                    grace.get_or_insert(now.saturating_add(drain));
                }
                // At most two completions and one input/output turn per poll.
                if std::mem::take(&mut reaped) && !self.tasks.is_empty() {
                    ritsu::coop::yield_now().await;
                    continue;
                }
                let wire_due = self.wire.deadline();
                let (joined, resumed) = {
                    let children = !self.tasks.is_empty();
                    let mut join = pin!(self.tasks.join_next());
                    // Keep all registrations alive across Pending. Any wake (including I/O) starts a turn.
                    let mut armed = false;
                    poll_fn(|cx| {
                        // Consume the selected permit before collecting, even if
                        // endpoint return and task completion woke us together.
                        let mut notified = false;
                        if !again {
                            if ready.is_none() {
                                ready.set(Some(self.budget.ready.notified()));
                            }
                            // I/O and child wakes need not retire this mailbox wait.
                            notified = ready.as_mut().as_pin_mut().unwrap().poll(cx).is_ready();
                            if notified {
                                ready.set(None);
                            }
                        }
                        if children {
                            // This wait is discarded on every ready return; only an actual
                            // park needs an owned registration for the connection task.
                            let mut probe = Context::from_waker(Waker::noop());
                            let join_cx = if armed || again || notified {
                                &mut probe
                            } else {
                                &mut *cx
                            };
                            if let Poll::Ready(Some((_, result))) = join.as_mut().poll(join_cx) {
                                return Poll::Ready((Some(result), armed));
                            }
                        }
                        if armed || again || notified {
                            return Poll::Ready((None, armed));
                        }
                        armed = true;
                        // The patrol also covers handlers whose protocol stream has retired.
                        // Only a turn that can park needs to find an earlier alarm.
                        let due = now
                            .saturating_add(1000)
                            .min(wire_due)
                            .min(grace.unwrap_or(u64::MAX))
                            .min(routes::age_due(self.age, self.stopped));
                        let bound = if now < alarm { due.min(alarm) } else { due };
                        let bound = if self.header_timeout < 10_000 {
                            bound.min(self.streams.field_block_deadline(self.header_timeout))
                        } else {
                            bound
                        };
                        let due = self.streams.deadline(self.pace.0, self.pace.1, bound);
                        if now >= alarm || due < alarm {
                            timer.set(Some(clock.until(due)));
                            alarm = due;
                            listener = None;
                        }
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
                    let mut probe = Context::from_waker(Waker::noop());
                    let next = pin!(self.tasks.join_next()).poll(&mut probe);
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
        // A peer that has left, or a scope that has run out of time, gets no more of it.
        // This closes the socket before any wait for a handler.
        let mut wire = (result != Err(Error::Cancel)).then_some(self.wire);
        if clean && wire.is_none() {
            // Every reply was flushed, but a handler may not have seen that yet.
            // Those that stay past the limit are aborted and joined below.
            let finished = async { while self.tasks.join_next().await.is_some() {} };
            let finished = ritsu::future::race(config.abort.cancelled(), finished);
            let _ = ritsu::time::timeout(config.cleanup, finished).await;
        }
        routes::teardown(&mut self.live);
        self.tasks.abort_all();
        if let Some(wire) = &mut wire {
            let limit = millis(config.connection.drain_timeout);
            let mut timer = pin!(clock.until(clock.ticks().saturating_add(limit)));
            let mut abort = pin!(config.abort.cancelled());
            let mut linger = pin!(wire.linger());
            poll_fn(|cx| {
                if timer.as_mut().poll(cx).is_ready() || abort.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(());
                }
                linger.as_mut().poll(cx)
            })
            .await;
        }
        drop(wire);
        let _ = ritsu::time::timeout(config.cleanup, async {
            while self.tasks.join_next().await.is_some() {}
        })
        .await;
        (if clean { Ok(()) } else { result }, self.tasks.len())
    }
}
