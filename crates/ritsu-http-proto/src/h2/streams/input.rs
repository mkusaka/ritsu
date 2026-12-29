use super::*;
use crate::h2::frame;

impl Streams {
    /// Process one event from this connection's codec in wire order. Pass
    /// false at END_HEADERS to refuse new work. Only Open and Trailers yield
    /// fields. Even refused and closed streams advance the same HPACK table.
    pub fn receive<'a>(
        &mut self,
        f: Frame<'a>,
        admit: bool,
    ) -> Result<(Action<'a>, Option<Fields>), Error> {
        let mut fields = None;
        let action = self.process(f, admit, |decoder, bytes, trailers| {
            let (decoded, length) = fields::decode(decoder, bytes, trailers)?;
            fields = decoded;
            Ok(length)
        })?;
        Ok(match action {
            Action::Open(key, _) if fields.is_none() => (Action::NotImplemented(key), None),
            Action::Open(..) | Action::Trailers(_) => (action, fields),
            _ => (action, None),
        })
    }

    pub(super) fn process<'a>(
        &mut self,
        f: Frame<'a>,
        admit: bool,
        decode: impl FnOnce(&mut hpack::Decoder, &[u8], bool) -> Result<Option<u64>, Error>,
    ) -> Result<Action<'a>, Error> {
        let id = f.stream;
        let end = f.flags & 1 != 0;
        if self.block.id != 0
            && (!matches!(f.payload, Payload::Continuation(_)) || self.block.id != id)
        {
            return Err(Error::Protocol);
        }
        match f.payload {
            Payload::Headers(bytes) | Payload::Continuation(bytes) => {
                if matches!(f.payload, Payload::Headers(_)) {
                    if id % 2 != 1 || id > LAST {
                        return Err(Error::Protocol);
                    }
                    if f.flags & 32 != 0 {
                        self.rates.pay(Cost::Priority, self.now)?;
                    }
                    self.block.id = id;
                    self.block.start = self.now;
                    self.block.end = end;
                    self.block.trailers = self.find(self.key(id)).is_some();
                    // Nobody receives this block, but it costs a full decode.
                    if !self.block.trailers && (id <= self.high || self.cut.is_some()) {
                        self.rates.pay(Cost::Priority, self.now)?;
                    }
                    self.block.count = 0;
                    self.block.bytes.clear();
                } else {
                    if self.block.id == 0 {
                        return Err(Error::Protocol);
                    }
                    if self.block.count == 16 {
                        return Err(Error::EnhanceYourCalm);
                    }
                    self.block.count += 1;
                }
                if bytes.len() > 65_536 - self.block.bytes.len() {
                    return Err(Error::EnhanceYourCalm);
                }
                // Avoid geometric growth beyond the per-block reserve.
                self.block.bytes.reserve_exact(bytes.len());
                self.block.bytes.extend_from_slice(bytes);
                if f.flags & 4 != 0 {
                    self.block.id = 0;
                    let fields = decode(&mut self.decoder, &self.block.bytes, self.block.trailers);
                    if let Err(e) = fields {
                        if e != Error::Protocol {
                            return Err(e);
                        }
                    }
                    return self.head(id, self.block.end, admit, fields);
                }
            }
            Payload::Settings(changes) => {
                self.rates.pay(Cost::Settings, self.now)?;
                for (setting, value) in changes.entries() {
                    if setting == 4 {
                        for s in &mut self.live {
                            if !s.ends.local && !rules::adjust(&mut s.send, value, self.initial) {
                                return Err(Error::FlowControl);
                            }
                        }
                        self.initial = value;
                    }
                }
                self.control()?;
                return Ok(Action::Ack);
            }
            Payload::SettingsAck => {
                self.rates.pay(Cost::Settings, self.now)?;
                self.awaiting = None;
            }
            Payload::Ping(bytes) => {
                // One BDP probe per batch of committed DATA, never banked.
                let cost = if !end && std::mem::take(&mut self.probe) {
                    Cost::Tiny
                } else {
                    Cost::Ping
                };
                self.rates.pay(cost, self.now)?;
                if !end {
                    self.control()?;
                    return Ok(Action::Pong(bytes));
                }
            }
            Payload::GoAway(last, code, _) => {
                if last > self.peer_cut {
                    return Err(Error::Protocol);
                }
                self.rates.pay(Cost::Tiny, self.now)?;
                self.peer_cut = rules::lower(self.peer_cut, last);
                return Ok(Action::GoAway(last, code));
            }
            Payload::Priority | Payload::StreamError(frame::Error::FrameSize) => {
                self.rates.pay(Cost::Priority, self.now)?;
                if matches!(f.payload, Payload::StreamError(_)) {
                    // §5.4.1 permits escalation: an idle stream cannot carry
                    // RST_STREAM. On a retired ID perform §5.1 minimal work.
                    return match self.active(id) {
                        Err(_) => Err(Error::FrameSize),
                        Ok(None) => Ok(Action::None),
                        Ok(Some(_)) => self.reject(id, Error::FrameSize),
                    };
                }
            }
            Payload::PriorityUpdate(target, _) => {
                self.rates.pay(Cost::Priority, self.now)?;
                if target % 2 != 1 || target > LAST {
                    return Err(Error::Protocol);
                }
                if target > self.high && !self.idle.contains(&target) {
                    if self.idle.len() + self.live.len() == MAX {
                        return Err(Error::Protocol);
                    }
                    if self.idle.is_empty() {
                        self.idle.reserve_exact(MAX);
                    }
                    self.idle.push(target);
                }
            }
            Payload::Skipped(_) => self.rates.pay(Cost::Tiny, self.now)?,
            Payload::WindowUpdate(n) if id == 0 => {
                if n < 256 {
                    self.rates.pay(Cost::Tiny, self.now)?;
                }
                if !rules::adjust(&mut self.send, n, 0) {
                    return Err(Error::FlowControl);
                }
            }
            Payload::Data(body) => {
                if body.is_empty() && (!end || self.find(self.key(id)).is_none()) {
                    self.rates.pay(Cost::Tiny, self.now)?;
                }
                return self.data(id, f.len, body, end);
            }
            Payload::Reset(_) | Payload::WindowUpdate(_) | Payload::StreamError(_) => {
                if matches!(f.payload, Payload::Reset(_)) {
                    self.rates.pay(Cost::Reset, self.now)?;
                }
                if matches!(
                    f.payload,
                    Payload::WindowUpdate(0..=255) | Payload::StreamError(_)
                ) {
                    self.rates.pay(Cost::Tiny, self.now)?;
                }
                let Some(i) = self.active(id)? else {
                    return Ok(Action::None);
                };
                match f.payload {
                    Payload::Reset(code) => {
                        self.close(i, true, true);
                        return Ok(Action::Cancelled(self.key(id), code));
                    }
                    Payload::WindowUpdate(n) => {
                        let s = &mut self.live[i];
                        if !s.ends.local && !rules::adjust(&mut s.send, n, 0) {
                            return self.reject(id, Error::FlowControl);
                        }
                    }
                    _ => return self.reject(id, Error::Protocol),
                }
            }
        }
        Ok(Action::None)
    }

    // An absent odd ID below the high-water mark is terminal, including gaps.
    fn active(&self, id: u32) -> Result<Option<usize>, Error> {
        if id % 2 != 1 || id > self.high {
            return Err(Error::Protocol);
        }
        Ok(self.find(self.key(id)))
    }

    fn head(
        &mut self,
        id: u32,
        end: bool,
        admit: bool,
        fields: Result<Option<u64>, Error>,
    ) -> Result<Action<'static>, Error> {
        let key = self.key(id);
        if !rules::claim(&mut self.high, id) {
            let Some(i) = self.active(id)? else {
                return Ok(Action::None);
            };
            let s = &self.live[i];
            if s.ends.remote {
                return self.reject(id, Error::StreamClosed);
            }
            if !end || fields != Ok(None) || s.declared.is_some_and(|n| n != s.received as u64) {
                return self.reject(id, Error::Protocol);
            }
            self.close(i, false, true);
            return Ok(Action::Trailers(key));
        }
        self.idle.retain(|&target| target > id);
        if self.cut.is_some() {
            return Ok(Action::None);
        }
        if !admit || self.live.len() + self.idle.len() >= MAX {
            return self.reject(id, Error::Refused);
        }
        let Ok(declared) = fields else {
            return self.reject(id, Error::Protocol);
        };
        if end && declared.unwrap_or(0) != 0 {
            return self.reject(id, Error::Protocol);
        }
        if self.live.is_empty() {
            self.live.reserve_exact(MAX);
        }
        self.live.push(Stream {
            id,
            ends: Ends {
                local: false,
                remote: end,
            },
            receive: Credit {
                free: INITIAL,
                held: 0,
                pending: 0,
            },
            send: self.initial.into(),
            received: 0,
            declared,
            queued: 0,
            opened: self.now,
            upload: Progress::begin(self.now),
            download: Progress::default(),
        });
        self.dispatched = id;
        Ok(Action::Open(key, end))
    }

    fn data<'a>(
        &mut self,
        id: u32,
        len: usize,
        body: &'a [u8],
        end: bool,
    ) -> Result<Action<'a>, Error> {
        let wire = u32::try_from(len).map_err(|_| Error::FlowControl)?;
        if body.len() > len {
            return Err(Error::Protocol);
        }
        let size = body.len() as u32;
        let index = self.active(id)?;
        let mut keep = 0;
        let mut error = None;
        if let Some(i) = index {
            let s = &self.live[i];
            let next = s.received as u64 + size as u64;
            if s.ends.remote {
                error = Some(Error::StreamClosed);
            } else if wire > s.receive.free {
                error = Some(Error::FlowControl);
            } else if s.declared.is_some_and(|n| next > n || (end && next != n)) {
                error = Some(Error::Protocol);
            } else if next > MIB as u64 {
                error = Some(Error::Cancel);
            } else {
                keep = size;
            }
        }
        // Always account for the full payload, even on the stream-error path.
        if !rules::charge(&mut self.receive, wire, keep) {
            return Err(Error::FlowControl);
        }
        let Some(i) = index else {
            return Ok(Action::None);
        };
        if let Some(e) = error {
            return self.reject(id, e);
        }
        let s = &mut self.live[i];
        assert!(rules::charge(&mut s.receive, wire, size));
        s.received += size;
        s.upload.record(self.now, size);
        if end {
            self.close(i, false, true);
        }
        Ok(Action::Data(self.key(id), body, end))
    }
}
