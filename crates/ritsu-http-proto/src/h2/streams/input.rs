use super::*;
use crate::h2::frame;

#[cfg_attr(verus_only, verus_verify)]
impl Streams {
    /// Process one event from this connection's codec in wire order. Pass
    /// false at END_HEADERS to refuse new work. Only Open and Trailers yield
    /// fields. Even refused and closed streams advance the same HPACK table.
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)), codec(f),
        ensures published(*old(self), *final(self), f, r),
    ))]
    pub fn receive<'a>(
        &mut self,
        f: Frame<'a>,
        admit: bool,
    ) -> Result<(Action<'a>, Option<Fields>), Error> {
        let mut fields = None;
        let action = self.process(f, admit, &mut fields, fields::decode)?;
        Ok(match action {
            Action::Open(key, _) if fields.is_none() => (Action::NotImplemented(key), None),
            Action::Open(..) | Action::Trailers(_) => (action, fields),
            _ => (action, None),
        })
    }

    #[cfg_attr(verus_only, verus_verify(spinoff_prover))]
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)), codec(f),
        forall|d: &mut Decoder, bytes: &[u8], t: bool| decode.requires((d,bytes,t)),
        ensures step(*old(self), *final(self), f, r),
    ))]
    pub(super) fn process<'a>(
        &mut self,
        f: Frame<'a>,
        admit: bool,
        out: &mut Option<Fields>,
        decode: impl FnOnce(&mut Decoder, &[u8], bool) -> Result<(Option<Fields>, Option<u64>), Error>,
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
                return self.field_block(&f, bytes, admit, out, decode);
            }
            Payload::Settings(_) => return self.settings_frame(f),
            Payload::SettingsAck => {
                self.pay(Cost::Settings)?;
                #[cfg(verus_only)]
                proof_decl! { let ghost before = *self; }
                self.awaiting = None;
                #[cfg(verus_only)]
                proof! {
                    connection_change(before, *self);
                    assert(paid(*old(self), *self, 3));
                }
                return Ok(Action::None);
            }
            Payload::Ping(bytes) => {
                let cost = self.ping_cost(end);
                self.pay(cost)?;
                if !end {
                    self.control()?;
                    return Ok(Action::Pong(bytes));
                }
                return Ok(Action::None);
            }
            Payload::GoAway(last, code, _) => {
                if last > self.peer_cut {
                    return Err(Error::Protocol);
                }
                self.pay(Cost::Tiny)?;
                #[cfg(verus_only)]
                proof_decl! { let ghost before = *self; }
                self.peer_cut = rules::lower(self.peer_cut, last);
                #[cfg(verus_only)]
                proof! { connection_change(before, *self); }
                return Ok(Action::GoAway(last, code));
            }
            Payload::Priority | Payload::StreamError(frame::Error::FrameSize) => {
                self.pay(Cost::Priority)?;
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
                self.pay(Cost::Priority)?;
                if target % 2 != 1 || target > LAST {
                    return Err(Error::Protocol);
                }
                if target > self.high && !self.idle.contains(&target) {
                    if self.idle.len() + self.live.len() == MAX {
                        return Err(Error::Protocol);
                    }
                    #[cfg(verus_only)]
                    proof_decl! { let ghost before = *self; }
                    if self.idle.is_empty() {
                        self.idle.reserve_exact(MAX);
                    }
                    self.idle.push(target);
                    #[cfg(verus_only)]
                    proof! { idle_insert(before, *self, target); }
                }
            }
            Payload::Skipped(_) => self.pay(Cost::Tiny)?,
            Payload::WindowUpdate(n) if id == 0 => {
                if n < 256 {
                    self.pay(Cost::Tiny)?;
                }
                #[cfg(verus_only)]
                proof_decl! { let ghost before = *self; }
                if !rules::adjust(&mut self.send, n, 0) {
                    return Err(Error::FlowControl);
                }
                #[cfg(verus_only)]
                proof! { connection_grant(*old(self), before, *self, f, n); }
            }
            Payload::Data(body) => {
                return self.data(id, f.len, body, end);
            }
            Payload::Reset(_) | Payload::WindowUpdate(_) | Payload::StreamError(_) => {
                return self.stream_control(&f);
            }
        }
        #[cfg(verus_only)]
        proof! {
            assert(valid(*self));
            assert(self.peer_cut == old(self).peer_cut && self.cut == old(self).cut);
            assert(self.high == old(self).high && self.connection == old(self).connection);
            assert(base(*old(self), *self));
            assert(ledger(*old(self), *self, f, Ok(Action::None)));
            assert(cost(*old(self), *self, f, Ok(Action::None)));
        }
        Ok(Action::None)
    }

    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)), codec(f), f.payload is Settings,
        ensures step(*old(self), *final(self), f, r),
    ))]
    fn settings_frame(&mut self, f: Frame<'_>) -> Result<Action<'static>, Error> {
        let Payload::Settings(changes) = f.payload else {
            unreachable!()
        };
        self.pay(Cost::Settings)?;
        self.apply_settings(changes)?;
        self.control()?;
        Ok(Action::Ack)
    }

    // One BDP probe per batch of committed DATA, never banked.
    #[cfg_attr(verus_only, verus_spec(cost => requires valid(*old(self)),
        ensures valid(*final(self)), bucket(cost) == (if !ack && old(self).probe { 4int } else { 2int }),
            *final(self) == (Streams { probe: ack && old(self).probe, ..*old(self) }),
        no_unwind
    ))]
    fn ping_cost(&mut self, ack: bool) -> Cost {
        if !ack && self.probe {
            self.probe = false;
            Cost::Tiny
        } else {
            Cost::Ping
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        match f.payload { Payload::Headers(b) | Payload::Continuation(b) => b@ == bytes@, _ => false },
        forall|d: &mut Decoder, data: &[u8], t: bool| decode.requires((d,data,t)),
        ensures step(*old(self), *final(self), *f, r),
    ))]
    fn field_block(
        &mut self,
        f: &Frame<'_>,
        bytes: &[u8],
        admit: bool,
        out: &mut Option<Fields>,
        decode: impl FnOnce(&mut Decoder, &[u8], bool) -> Result<(Option<Fields>, Option<u64>), Error>,
    ) -> Result<Action<'static>, Error> {
        self.append(f, bytes)?;
        if f.flags & 4 == 0 {
            return Ok(Action::None);
        }
        #[cfg(verus_only)]
        proof_decl! { let ghost ready = *self; }
        self.block.id = 0;
        let block = if matches!(f.payload, Payload::Headers(_)) {
            bytes
        } else {
            &self.block.bytes
        };
        #[cfg(verus_only)]
        proof! {
            assert(block@ == header_block(*old(self), *f));
        }
        let fields = match decode(&mut self.decoder, block, self.block.trailers) {
            Ok((decoded, length)) => {
                *out = decoded;
                Ok(length)
            }
            Err(Error::Protocol) => Err(Error::Protocol),
            Err(e) => return Err(e),
        };
        #[cfg(verus_only)]
        proof! {
            assert(self.live@ == ready.live@);
            assert(self.block.bytes@ == ready.block.bytes@);
            assert(valid(*self));
        }
        self.head(f.stream, self.block.end, admit, fields)
    }

    #[cfg_attr(verus_only, verus_verify(spinoff_prover))]
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)), codec(*f),
        match f.payload {
            Payload::Reset(_) => true,
            Payload::StreamError(e) => e != frame::Error::FrameSize,
            Payload::WindowUpdate(_) => f.stream != 0,
            _ => false,
        },
        ensures step(*old(self), *final(self), *f, r),
    ))]
    fn stream_control(&mut self, f: &Frame<'_>) -> Result<Action<'static>, Error> {
        let id = f.stream;
        if matches!(f.payload, Payload::Reset(_)) {
            self.pay(Cost::Reset)?;
        }
        if matches!(
            f.payload,
            Payload::WindowUpdate(0..=255) | Payload::StreamError(_)
        ) {
            self.pay(Cost::Tiny)?;
        }
        let Some(i) = self.active(id)? else {
            #[cfg(verus_only)]
            proof! {
                assert(*self == (Streams { rates: self.rates, ..*old(self) }));
                assert(base(*old(self), *self));
                assert(ledger(*old(self), *self, *f, Ok(Action::None)));
                assert(cost(*old(self), *self, *f, Ok(Action::None)));
            }
            return Ok(Action::None);
        };
        let result = match f.payload {
            Payload::Reset(code) => {
                self.close(i, true, true);
                Ok(Action::Cancelled(self.key(id), code))
            }
            Payload::WindowUpdate(n) => {
                #[cfg(verus_only)]
                proof_decl! { let ghost before = *self; }
                if !self.live[i].ends.local && !rules::adjust(&mut self.live[i].send, n, 0) {
                    #[cfg(verus_only)]
                    proof! {
                        assert(self.live@ =~= before.live@);
                        adjusted_row(before, *self, i as int);
                    }
                    return self.reject(id, Error::FlowControl);
                }
                #[cfg(verus_only)]
                proof! {
                    adjusted_row(before, *self, i as int);
                    assert(window_result(*old(self), *self, id, n, Ok(Action::None)));
                }
                Ok(Action::None)
            }
            _ => self.reject(id, Error::Protocol),
        };
        #[cfg(verus_only)]
        proof! {
            assert(base(*old(self), *self));
            assert(delivery(*old(self), *self, *f, result));
            assert(action_slots(*old(self), *self, result));
            assert(ledger(*old(self), *self, *f, result));
            assert(result.is_ok() ==> cost(*old(self), *self, *f, result));
        }
        result
    }

    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        match f.payload { Payload::Headers(b) | Payload::Continuation(b) => b@ == bytes@, _ => false },
        ensures valid(*final(self)), *final(self) == (Streams { rates: final(self).rates, block: final(self).block, ..*old(self) }),
            r.is_ok() ==> fragment_cost(*old(self), *final(self), *f),
            forall|i: int| 0 <= i < 5 ==> final(self).rates.0[i] == old(self).rates.0[i],
    ))]
    fn append(&mut self, f: &Frame<'_>, bytes: &[u8]) -> Result<(), Error> {
        let id = f.stream;
        if matches!(f.payload, Payload::Headers(_)) {
            if id % 2 != 1 || id > LAST {
                return Err(Error::Protocol);
            }
            if f.flags & 32 != 0 {
                self.pay(Cost::Priority)?;
            }
            self.block.id = id;
            self.block.start = self.now;
            self.block.end = f.flags & 1 != 0;
            self.block.trailers = self.find(self.key(id)).is_some();
            // Nobody receives this block, but it costs a full decode.
            if !self.block.trailers && (id <= self.high || self.cut.is_some()) {
                #[cfg(verus_only)]
                proof! { input_valid(*old(self), *self); }
                #[cfg(verus_only)]
                proof_decl! { let ghost before = *self; }
                self.pay(Cost::Priority)?;
                #[cfg(verus_only)]
                proof! {
                    if f.flags & 32 != 0 {
                        paid_twice(*old(self), before, *self, 5);
                    } else {
                        assert(before == *old(self) || before.rates == old(self).rates);
                    }
                    assert(paid(*old(self), *self, 5));
                }
            }
            #[cfg(verus_only)]
            proof! {
                if f.flags & 32 != 0 || (!present(old(self).live@,id) && (id <= old(self).high || old(self).cut.is_some())) {
                    assert(paid(*old(self), *self, 5));
                }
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
        #[cfg(verus_only)]
        proof! {
            assert(self.block.start <= self.now && self.block.count <= 16);
            input_valid(*old(self), *self);
        }
        if bytes.len() > 65_536 - self.block.bytes.len() {
            return Err(Error::EnhanceYourCalm);
        }
        // A complete HEADERS borrows the codec's frame. Only fragments need storage.
        if !matches!(f.payload, Payload::Headers(_)) || f.flags & 4 == 0 {
            // Avoid geometric growth beyond the per-block reserve.
            self.block.bytes.reserve_exact(bytes.len());
            self.block.bytes.extend_from_slice(bytes);
        }
        #[cfg(verus_only)]
        proof! {
            if f.payload is Headers {
                assert(self.block.bytes@ =~= if f.flags & 4 == 0 { bytes@ } else { Seq::<u8>::empty() });
                if f.flags & 32 != 0 || (!present(old(self).live@,id) && (id <= old(self).high || old(self).cut.is_some())) {
                    assert(paid(*old(self), *self, 5));
                }
                assert(self.block.count == 0);
            } else {
                assert(self.block.bytes@ =~= old(self).block.bytes@ + bytes@);
                assert(self.block.count == old(self).block.count + 1);
            }
            assert(fragment_cost(*old(self),*self,*f));
            assert(self.block.bytes.len() <= 65536);
            input_valid(*old(self), *self);
        }
        Ok(())
    }

    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)), settings_ok(changes.pairs@),
        ensures settings_result(*old(self), *final(self), changes.pairs@, r.is_ok()),
    ))]
    fn apply_settings(&mut self, changes: crate::h2::settings::Changes<'_>) -> Result<(), Error> {
        let mut entries = changes.entries();
        #[cfg_attr(verus_only, verus_spec(
            invariant entries.pairs@ == changes.pairs@, entries.pos <= entries.pairs.len(),
                settings_ok(entries.pairs@), valid(*old(self)),
                adjusted(*old(self), *self, old(self).live.len() as int, self.initial),
                self.initial == window(changes.pairs@,entries.pos as int,old(self).initial),
            decreases entries.pairs.len() - entries.pos,
        ))]
        loop {
            let Some((setting, value)) = entries.next() else {
                return Ok(());
            };
            #[cfg(verus_only)]
            proof! { reveal_with_fuel(window, 2); }
            if setting == 4 {
                #[cfg(verus_only)]
                proof_decl! { let ghost before = *self; }
                let result = self.apply_window(value);
                #[cfg(verus_only)]
                proof! {
                    if result.is_err() {
                        partial_settings(*old(self), before, *self, changes.pairs@, entries.pos - 1);
                    }
                }
                result?;
            }
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)), value <= LAST,
        ensures r.is_ok() ==> adjusted(*old(self), *final(self), old(self).live.len() as int, value)
            && final(self).initial == value,
        r.is_err() ==> final(self).initial == old(self).initial &&
            exists|i: int| 0 <= i < old(self).live.len() && adjusted(*old(self), *final(self), i, value),
    ))]
    fn apply_window(&mut self, value: u32) -> Result<(), Error> {
        let mut i = 0;
        #[cfg_attr(verus_only, verus_spec(
            invariant i <= self.live.len(), self.initial == old(self).initial,
                adjusted(*old(self), *self, i as int, value), value <= LAST,
            decreases self.live.len() - i,
        ))]
        while i < self.live.len() {
            #[cfg(verus_only)]
            proof_decl! { let ghost before = *self; }
            let s = &mut self.live[i];
            if !s.ends.local && !rules::adjust(&mut s.send, value, self.initial) {
                #[cfg(verus_only)]
                proof! {
                    assert(self.live@ =~= before.live@);
                    assert(adjusted(*old(self), *self, i as int, value));
                }
                return Err(Error::FlowControl);
            }
            #[cfg(verus_only)]
            proof! { changed(before, *self, i as int); }
            i += 1;
        }
        self.initial = value;
        Ok(())
    }

    #[cfg_attr(verus_only, verus_spec(
        requires old(self).idle.len() <= MAX,
        ensures *final(self) == (Streams { idle: final(self).idle, ..*old(self) }),
            final(self).idle.len() <= old(self).idle.len(),
            forall|j: int| 0 <= j < final(self).idle.len() ==> final(self).idle@[j] > id
                && old(self).idle@.contains(final(self).idle@[j]),
    ))]
    fn retire_idle(&mut self, id: u32) {
        let mut kept = 0;
        let mut i = 0;
        #[cfg_attr(verus_only, verus_spec(
            invariant kept <= i <= self.idle.len(), self.idle.len() == old(self).idle.len(),
                *self == (Streams { idle: self.idle, ..*old(self) }),
                forall|j: int| i <= j < self.idle.len() ==> self.idle@[j] == old(self).idle@[j],
                forall|j: int| 0 <= j < kept ==> self.idle@[j] > id && old(self).idle@.contains(self.idle@[j]),
            decreases self.idle.len() - i,
        ))]
        while i < self.idle.len() {
            let target = self.idle[i];
            if target > id {
                if kept != i {
                    self.idle[kept] = target;
                }
                kept += 1;
            }
            i += 1;
        }
        self.idle.truncate(kept);
    }

    // An absent odd ID below the high-water mark is terminal, including gaps.
    #[cfg_attr(verus_only, verus_spec(r => requires indexed(self.live@, self.order@), ensures
        r.is_ok() == (id % 2 == 1 && id <= self.high),
        r.is_ok() ==> r.unwrap().is_some() == present(self.live@,id),
        r.is_ok() && r.unwrap().is_some() ==> r.unwrap().unwrap() < self.live.len()
            && self.live@[r.unwrap().unwrap() as int].id == id,
        no_unwind
    ))]
    fn active(&self, id: u32) -> Result<Option<usize>, Error> {
        if id % 2 != 1 || id > self.high {
            return Err(Error::Protocol);
        }
        Ok(self.find(self.key(id)))
    }

    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        ensures header(*old(self), *final(self), id, r),
    ))]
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
            if !end || fields != Ok(None) || matches!(s.declared, Some(n) if n != s.received as u64)
            {
                return self.reject(id, Error::Protocol);
            }
            self.close(i, false, true);
            return Ok(Action::Trailers(key));
        }
        self.retire_idle(id);
        #[cfg(verus_only)]
        proof! {
            assert forall|j: int| 0 <= j < self.idle.len() implies id < self.idle@[j] <= LAST && self.idle@[j] % 2 == 1 by {
                let k = choose|k: int| 0 <= k < old(self).idle.len() && old(self).idle@[k] == self.idle@[j];
                assert(old(self).idle@[k] <= LAST);
            }
            assert(valid(*self));
        }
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
        let n = self.live.len();
        // Keep small connections small, without rounding the limit up to 128.
        if matches!(n, 0 | 4 | 8 | 16 | 32 | 64) {
            let more = n.max(4).min(MAX - n);
            self.live.reserve_exact(more);
            self.order.reserve_exact(more);
        }
        self.order.push(self.live.len() as u8);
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
            send: self.initial as i64,
            received: 0,
            declared,
            queued: 0,
            opened: self.now,
            read: self.now,
            upload: Progress::begin(self.now),
            download: Progress::begin(0),
        });
        #[cfg(verus_only)]
        proof! {
            assert(self.live@.drop_last() =~= old(self).live@);
            pushed(*old(self), *self, id);
        }
        self.dispatched = id;
        #[cfg(verus_only)]
        proof! { assert(valid(*self)); assert(self.live@.last().id == id); }
        Ok(Action::Open(key, end))
    }

    #[cfg_attr(verus_only, verus_verify(spinoff_prover))]
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        ensures payload(*old(self), *final(self), id, len, body, end, r),
    ))]
    fn data<'a>(
        &mut self,
        id: u32,
        len: usize,
        body: &'a [u8],
        end: bool,
    ) -> Result<Action<'a>, Error> {
        if len > u32::MAX as usize {
            return Err(Error::FlowControl);
        }
        let wire = len as u32;
        if body.len() > len {
            return Err(Error::Protocol);
        }
        let size = body.len() as u32;
        let index = self.active(id)?;
        if index.is_none() || (body.is_empty() && !end) {
            self.pay(Cost::Tiny)?;
        }
        let mut keep = 0;
        let mut error = None;
        if let Some(i) = index {
            error = data_problem(&self.live[i], wire, size, end);
            if error.is_none() {
                keep = size;
            }
        }
        // Always account for the full payload, even on the stream-error path.
        if !rules::charge(&mut self.receive, wire, keep) {
            return Err(Error::FlowControl);
        }
        let Some(i) = index else {
            #[cfg(verus_only)]
            proof! {
                input_valid(*old(self), *self);
                assert(paid(*old(self), *self, 4));
                assert(flows(*old(self), *self, 0, 0, 0, 0));
            }
            return Ok(Action::None);
        };
        if let Some(e) = error {
            #[cfg(verus_only)]
            proof! {
                assert(self.live@ == old(self).live@);
                assert(keep == 0);
                assert(self.receive.held == old(self).receive.held);
                input_valid(*old(self), *self);
            }
            return self.reject(id, e);
        }
        #[cfg(verus_only)]
        proof! { assert(keep == size); }
        #[cfg(verus_only)]
        proof_decl! { let ghost before = *old(self); }
        #[cfg(verus_only)]
        proof_with! { Ghost(before) }
        self.store_data(i, wire, body, end);
        Ok(Action::Data(self.key(id), body, end))
    }

    #[cfg_attr(verus_only, verus_verify(spinoff_prover))]
    #[cfg_attr(verus_only, verus_spec(
        with Ghost(before): Ghost<Streams>
        requires valid(before), i < before.live.len(), body.len() <= wire,
            *old(self) == (Streams { rates: old(self).rates, receive: old(self).receive, ..before }),
            old(self).receive.held == before.receive.held + body.len(),
            old(self).receive.free + wire == before.receive.free,
            old(self).receive.pending + body.len() == before.receive.pending + wire,
            wire <= before.live@[i as int].receive.free,
            before.live@[i as int].received + body.len() <= u32::MAX,
            valid_rates(old(self).rates, before.now),
        ensures flows(before, *final(self), before.live@[i as int].id, body.len() as int, 0, 0),
            final(self).receive.free == old(self).receive.free,
            final(self).receive.pending >= old(self).receive.pending,
            final(self).rates == old(self).rates, final(self).controls == old(self).controls,
            final(self).probe == old(self).probe,
    ))]
    fn store_data(&mut self, i: usize, wire: u32, body: &[u8], end: bool) {
        let size = body.len() as u32;
        let s = &mut self.live[i];
        assert!(rules::charge(&mut s.receive, wire, size));
        s.received += size;
        s.upload.record(self.now, size);
        // The first unread bytes start the clock of the handler.
        if s.receive.held == size {
            s.read = self.now;
        }
        #[cfg(verus_only)]
        proof! {
            changed(before, *self, i as int);
            assert(total(self.live@,true) == self.receive.held);
            assert(total(self.live@,false) == self.queued);
            assert(valid(*self));
            assert(kept(before, *self, 0));
        }
        // The last credit of the connection went: its waiting streams start afresh.
        if size != 0 && self.receive.held == MIB {
            self.restart_waiting();
        }
        if end {
            self.close(i, false, true);
        }
    }
}

#[cfg_attr(verus_only, verus_spec(error => ensures
    error == data_error(*s, wire, size, end),
    error.is_none() ==> !s.ends.remote && wire <= s.receive.free
        && s.received + size <= u32::MAX,
))]
fn data_problem(s: &Stream, wire: u32, size: u32, end: bool) -> Option<Error> {
    #[cfg(verus_only)]
    proof! { reveal(data_error); }
    let next = s.received as u64 + size as u64;
    if s.ends.remote {
        Some(Error::StreamClosed)
    } else if wire > s.receive.free {
        Some(Error::FlowControl)
    } else if matches!(s.declared, Some(n) if next > n || (end && next != n)) {
        Some(Error::Protocol)
    } else if next > u32::MAX as u64 {
        // Only what the offsets can count. Windows bound the unread part,
        // and the reader enforces the limit of the application.
        Some(Error::Cancel)
    } else {
        None
    }
}
