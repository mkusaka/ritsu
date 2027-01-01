use limits::{Cost, Progress, Rates};
use rules::{Credit, Ends};
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
const INITIAL: u32 = 65_535;
#[cfg_attr(verus_only, verus_verify)]
const MIB: u32 = 1_048_576;
// One window for each admitted stream: unread bodies cannot take another's credit.
#[cfg_attr(verus_only, verus_verify)]
const RECEIVE: u32 = 6_553_500; // A literal: the product costs the solver its limit.
const _: () = assert!(RECEIVE == MAX as u32 * INITIAL);
#[cfg_attr(verus_only, verus_verify)]
const MAX: usize = 100;
#[cfg_attr(verus_only, verus_verify)]
const LAST: u32 = 0x7fff_ffff;
/// 30 s without progress, or below 240 B/s after 30 s.
#[cfg_attr(verus_only, verus_verify)]
pub const PACE: Pace = Pace {
    stall: 30_000,
    grace: 30_000,
    rate: 240,
};

/// A command destination. Connection epochs must not be reused while commands exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify, derive(Structural))]
pub struct Key {
    connection: u64,
    id: u32,
}

#[cfg_attr(verus_only, verus_verify)]
impl Key {
    /// Wire identifier for output.
    #[cfg_attr(verus_only, verus_spec(r => ensures r == key_id(self) no_unwind))]
    pub fn id(self) -> u32 {
        self.id
    }
}

pub use limits::{Error, Pace};

/// Exactly one action per input. ACK and reset actions reserve a control slot;
/// retire it with [`Streams::control_sent`] when selected for output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify)]
pub enum Action<'a> {
    /// No delivery, including minimally processed late frames.
    None,
    /// First complete head; dispatch once. Boolean is remote END_STREAM.
    Open(Key, bool),
    /// A valid classic CONNECT: respond with 501, never dispatch a tunnel.
    NotImplemented(Key),
    /// Unpadded content and remote END_STREAM. Copy before the next codec call.
    Data(Key, &'a [u8], bool),
    /// Final field block.
    Trailers(Key),
    /// Cancel outstanding work, forget queued output and send RST_STREAM.
    Reset(u32, Error),
    /// Peer reset: cancel outstanding work without echoing.
    Cancelled(Key, u32),
    /// Send empty SETTINGS ACK.
    Ack,
    /// Echo these bytes with ACK.
    Pong([u8; 8]),
    /// Peer is draining. No pushed streams need retrying.
    GoAway(u32, u32),
}

#[cfg_attr(verus_only, verus_verify)]
struct Stream {
    id: u32,
    ends: Ends,
    receive: Credit,
    send: i64,
    received: u32,
    declared: Option<u64>,
    queued: u32,
    opened: u64,
    upload: Progress,
    download: Progress,
}

#[cfg_attr(verus_only, verus_verify)]
struct Block {
    id: u32,
    start: u64,
    end: bool,
    count: u8,
    trailers: bool,
    bytes: Vec<u8>,
}

impl Streams {
    /// Shorten an existing alarm if [`Self::tick_with`] can expire a limit earlier.
    pub fn deadline(&self, incoming: Pace, outgoing: Pace, mut due: u64) -> u64 {
        if let Some(at) = self.awaiting {
            due = due.min(at.saturating_add(10_000));
        }
        if self.block.id != 0 {
            due = due.min(self.block.start.saturating_add(10_000));
        }
        if let Some(progress) = &self.transport {
            due = progress.deadline(outgoing, due);
        }
        if self.queued != 0 && self.send == 0 {
            due = self.download.deadline(outgoing, due);
        }
        for stream in &self.live {
            due = due.min(stream.opened.saturating_add(300_000));
            if !stream.ends.remote {
                due = stream.upload.deadline(incoming, due);
            }
            if stream.ends.remote && stream.receive.held != 0 && self.receive.held > MIB {
                due = due.min(stream.upload.last.saturating_add(incoming.stall));
            }
            if stream.queued != 0 {
                due = stream.download.deadline(outgoing, due);
            }
        }
        due
    }
}

/// One bounded stream table per connection. Dropping it cancels all protocol
/// state; the owner still has to stop children and release their storage.
#[cfg_attr(verus_only, verus_verify)]
pub struct Streams {
    connection: u64,
    high: u32,
    dispatched: u32,
    cut: Option<u32>,
    peer_cut: u32,
    live: Vec<Stream>,
    // Slots in increasing wire-ID order. Removal shifts at most 99 bytes.
    order: Vec<u8>,
    idle: Vec<u32>,
    receive: Credit,
    send: i64,
    initial: u32,
    block: Block,
    decoder: Decoder,
    rates: Rates,
    now: u64,
    awaiting: Option<u64>,
    controls: u8,
    probe: bool,
    queued: u32,
    download: Progress,
    transport: Option<Progress>,
}

#[cfg_attr(verus_only, verus_verify)]
impl Streams {
    /// Start at time zero. Reserve 100 stream windows of receive space before
    /// selecting the first connection grant; only 65,535 bytes are spendable initially.
    #[cfg_attr(verus_only, verus_spec(s => ensures start(s, connection),
    ))]
    pub fn new(connection: u64) -> Self {
        Self {
            connection,
            high: 0,
            dispatched: 0,
            cut: None,
            peer_cut: LAST,
            live: Vec::new(),
            order: Vec::new(),
            idle: Vec::new(),
            receive: Credit {
                free: INITIAL,
                held: 0,
                pending: RECEIVE - INITIAL,
            },
            send: INITIAL as i64,
            initial: INITIAL,
            block: Block {
                id: 0,
                start: 0,
                end: false,
                count: 0,
                trailers: false,
                bytes: Vec::new(),
            },
            decoder: Decoder::default(),
            rates: Rates::new(),
            now: 0,
            awaiting: None,
            controls: 0,
            probe: false,
            queued: 0,
            download: Progress::begin(0),
            transport: None,
        }
    }

    #[cfg_attr(verus_only, verus_spec(k => ensures k.id == id, k.connection == self.connection no_unwind))]
    fn key(&self, id: u32) -> Key {
        Key {
            connection: self.connection,
            id,
        }
    }

    #[cfg_attr(verus_only, verus_spec(r => requires indexed(self.live@, self.order@),
        ensures r.is_some() == present(self.live@, id),
            r.is_some() ==> r.unwrap() < self.order.len() && self.live@[self.order@[r.unwrap() as int] as int].id == id,
        no_unwind
    ))]
    fn rank(&self, id: u32) -> Option<usize> {
        let mut lo = 0;
        let mut hi = self.order.len();
        #[cfg_attr(verus_only, verus_spec(
            invariant lo <= hi <= self.order.len(), indexed(self.live@, self.order@),
                forall|j: int| 0 <= j < self.order.len() && (j < lo || j >= hi) ==>
                    self.live@[self.order@[j] as int].id != id,
            decreases hi - lo,
        ))]
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let current = self.live[self.order[mid] as usize].id;
            if current < id {
                lo = mid + 1;
            } else if current > id {
                hi = mid;
            } else {
                return Some(mid);
            }
        }
        #[cfg(verus_only)]
        proof! {
            assert forall |i:int| 0 <= i < self.live.len() implies self.live@[i].id != id by {
                assert(covered_slot(self.order@, i));
                let j = choose |j:int| 0 <= j < self.order.len() && self.order@[j] == i;
                assert(self.live@[self.order@[j] as int].id != id);
            }
        }
        None
    }

    #[cfg_attr(verus_only, verus_spec(r => requires indexed(self.live@, self.order@), ensures
        r.is_some() == (self.connection == key.connection && present(self.live@, key.id)),
        r.is_some() ==> r.unwrap() < self.live.len() && self.live@[r.unwrap() as int].id == key.id,
        no_unwind
    ))]
    fn find(&self, key: Key) -> Option<usize> {
        let i = self.order[self.rank(key.id)?] as usize;
        if rules::matches(self.connection, self.live[i].id, key.connection, key.id) {
            Some(i)
        } else {
            None
        }
    }

    /// Stop admission. Repeated GOAWAYs cannot increase the retry boundary.
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        ensures quiet(*old(self), *final(self)), valid(*final(self)), cut(*final(self)) == r,
            stopped(*final(self)), !stopped(*old(self)) ==> r == dispatched(*old(self)),
            slots(*final(self)) == slots(*old(self)),
    ))]
    pub fn stop(&mut self) -> u32 {
        let last = rules::lower(self.cut.unwrap_or(LAST), self.dispatched);
        self.cut = Some(last);
        last
    }

    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        ensures quiet(*old(self), *final(self)), final(self).now == old(self).now,
            final(self).controls == old(self).controls + (if r.is_ok() { 1int } else { 0int }),
            *final(self) == (Streams { controls: final(self).controls, ..*old(self) }),
        no_unwind
    ))]
    fn control(&mut self) -> Result<(), Error> {
        if self.controls == 128 {
            return Err(Error::EnhanceYourCalm);
        }
        self.controls += 1;
        Ok(())
    }

    /// Retire exactly one committed control action, not each short write.
    #[cfg_attr(verus_only, verus_spec(requires valid(*old(self)), slots(*old(self)) > 0,
        ensures quiet(*old(self), *final(self)), slots(*final(self)) + 1 == slots(*old(self)),
        no_unwind
    ))]
    pub fn control_sent(&mut self) {
        assert!(self.controls != 0, "no outstanding control action");
        self.controls -= 1;
    }

    /// Start the receipt deadline when the codec finishes a local SETTINGS write.
    #[cfg_attr(verus_only, verus_spec(requires valid(*old(self)),
        ensures quiet(*old(self), *final(self)), slots(*final(self)) == slots(*old(self)),
    ))]
    pub fn settings_written(&mut self) {
        self.awaiting.get_or_insert(self.now);
    }

    /// Record accepted transport bytes and whether any output still needs writing.
    #[cfg_attr(verus_only, verus_spec(requires valid(*old(self)),
        ensures quiet(*old(self), *final(self)), slots(*final(self)) == slots(*old(self)),
    ))]
    pub fn written(&mut self, bytes: u32, pending: bool) {
        if pending {
            let mut progress = match self.transport.take() {
                Some(p) => p,
                None => Progress::begin(self.now),
            };
            #[cfg(verus_only)]
            proof! { assert(timed(progress, self.now)); }
            progress.record(self.now, bytes);
            #[cfg(verus_only)]
            proof! { assert(timed(progress, self.now)); }
            self.transport = Some(progress);
        } else {
            self.transport = None;
        }
        #[cfg(verus_only)]
        proof! { assert(valid(*self)); assert(rows(*old(self), *self, 0, 0, 0, 0)); }
    }

    /// As [Self::tick_with] with [PACE] in both directions.
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)), clock(*old(self)) <= now,
        ensures passive(*old(self), *final(self), r),
    ))]
    pub fn tick(&mut self, now: u64) -> Result<Action<'static>, Error> {
        self.tick_with(now, PACE, PACE)
    }

    /// Advance before input or output and on timer expiry. Repeat at the same
    /// instant until None to drain simultaneous stream cancellations.
    /// The limits are for request bodies, and for responses and the transport.
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)), clock(*old(self)) <= now,
        ensures passive(*old(self), *final(self), r),
    ))]
    pub fn tick_with(
        &mut self,
        now: u64,
        incoming: Pace,
        outgoing: Pace,
    ) -> Result<Action<'static>, Error> {
        assert!(now >= self.now);
        self.now = now;
        #[cfg(verus_only)]
        proof! { later(*old(self), *self); }
        if matches!(self.awaiting, Some(at) if now - at >= 10_000) {
            return Err(Error::SettingsTimeout);
        }
        if (self.block.id != 0 && now - self.block.start >= 10_000)
            || matches!(&self.transport, Some(p) if p.slow(now, outgoing))
            || (self.queued != 0 && self.send == 0 && self.download.slow(now, outgoing))
        {
            return Err(Error::EnhanceYourCalm);
        }
        let mut i = 0;
        #[cfg_attr(verus_only, verus_spec(
            invariant i <= self.live.len(), valid(*self), self.now == now,
                *self == (Streams { now, ..*old(self) }),
            decreases self.live.len() - i,
        ))]
        while i < self.live.len() {
            let s = &self.live[i];
            if now - s.opened >= 300_000
                || (!s.ends.remote && s.upload.slow(now, incoming))
                || (s.queued != 0 && s.download.slow(now, outgoing))
                // A whole upload that nobody reads. Past 1 MiB of unread bytes
                // on the connection it is paced like an unfinished one.
                || (s.ends.remote
                    && s.receive.held != 0
                    && self.receive.held > MIB
                    && now - s.upload.last >= incoming.stall)
            {
                return self.reject(s.id, Error::Cancel);
            }
            i += 1;
        }
        Ok(Action::None)
    }

    #[cfg_attr(verus_only, verus_spec(
        requires valid(*old(self)), i < old(self).live.len(),
        ensures valid(*final(self)), deletion(*old(self), *final(self), i as int),
    ))]
    fn remove(&mut self, i: usize) {
        let last = self.live.len() - 1;
        let at = self.rank(self.live[i].id).unwrap();
        let moved = if i == last { at } else { self.rank(self.live[last].id).unwrap() };
        self.order[moved] = i as u8;
        self.order.remove(at);
        let s = self.live.swap_remove(i);
        #[cfg(verus_only)]
        proof! {
            swapped(*old(self), *self, i as int);
            removed_index(*old(self), *self, i as int, at as int, moved as int);
            summand(old(self).live@, i as int, true);
            summand(old(self).live@, i as int, false);
        }
        self.queued -= s.queued;
        // The endpoint is terminal; all unread bytes are discarded, never
        // credited to the stream. Stale consumption reports miss the lookup.
        rules::release(&mut self.receive, s.receive.held);
    }

    #[cfg_attr(verus_only, verus_spec(
        requires valid(*old(self)), i < old(self).live.len(),
        ensures valid(*final(self)), closing(*old(self), *final(self), i as int, local, remote),
    ))]
    fn close(&mut self, i: usize, local: bool, remote: bool) {
        let ends = rules::finish(self.live[i].ends, local, remote);
        if ends.local && ends.remote {
            self.remove(i);
        } else {
            self.live[i].ends = ends;
            #[cfg(verus_only)]
            proof! { changed(*old(self), *self, i as int); }
        }
    }

    #[cfg_attr(verus_only, verus_verify(spinoff_prover))]
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        ensures passive(*old(self), *final(self), r),
            r.is_ok() ==> r == Ok(Action::Reset(id, error)) && cancelled(*old(self), *final(self), id),
            reset_cost(*old(self), *final(self), r),
    ))]
    fn reject(&mut self, id: u32, error: Error) -> Result<Action<'static>, Error> {
        if !matches!(error, Error::NoError) {
            self.pay(Cost::Local)?;
        }
        self.control()?;
        #[cfg(verus_only)]
        proof! {
            assert(*self == (Streams { controls: self.controls, rates: self.rates, ..*old(self) }));
            assert(reset_cost(*old(self), *self, Ok(Action::Reset(id, error))));
        }
        let index = self.find(self.key(id));
        #[cfg(verus_only)]
        proof_decl! { let ghost before = *self; }
        if let Some(i) = index {
            self.close(i, true, true);
        }
        #[cfg(verus_only)]
        proof! { rejected_row(*old(self), before, *self, id, index); }
        Ok(Action::Reset(id, error))
    }

    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        ensures valid(*final(self)), *final(self) == (Streams { rates: final(self).rates, ..*old(self) }),
            r.is_ok() ==> paid(*old(self), *final(self), bucket(cost)),
            forall|j: int| 0 <= j < 6 && j != bucket(cost) ==> final(self).rates.0[j] == old(self).rates.0[j],
    ))]
    fn pay(&mut self, cost: Cost) -> Result<(), Error> {
        self.rates.pay(cost, self.now)
    }

    /// Report a DATA delivery that could not acquire storage, before the next frame.
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        ensures passive(*old(self), *final(self), r),
            stale_key(*old(self),key) ==> quiet_table(*old(self), *final(self)),
            r.is_ok() && !stale_key(*old(self),key) ==> cancelled(*old(self), *final(self), key_id(key)),
            r.is_ok() ==> paid(*old(self), *final(self), 4) && local(*old(self), *final(self), r),
    ))]
    pub fn discard_data(&mut self, key: Key) -> Result<Action<'static>, Error> {
        self.pay(Cost::Tiny)?;
        self.cancel(key)
    }

    /// Abort a live stream, or cancel unread input after flushing an early reply.
    /// A stale command is inert.
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        ensures passive(*old(self), *final(self), r),
            stale_key(*old(self),key) ==> *final(self) == *old(self) && r == Ok(Action::None),
            r.is_ok() && !stale_key(*old(self),key) ==> cancelled(*old(self), *final(self), key_id(key)),
            !stale_key(*old(self),key) && r.is_ok() ==> r == Ok(Action::Reset(key_id(key),
                if local_end(*old(self), key) { Error::NoError } else { Error::Cancel })),
            valid(*final(self)), r.is_ok() ==> stale_key(*final(self), key),
            reset_cost(*old(self), *final(self), r),
    ))]
    pub fn cancel(&mut self, key: Key) -> Result<Action<'static>, Error> {
        let Some(i) = self.find(key) else {
            return Ok(Action::None);
        };
        self.reject(
            key.id,
            if self.live[i].ends.local {
                Error::NoError
            } else {
                Error::Cancel
            },
        )
    }

    /// Release consumed or discarded content through an absolute body offset.
    /// Replays, stale commands and reports beyond the delivered prefix do nothing.
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        ensures consumed(*old(self), *final(self), key, through, r),
        no_unwind
    ))]
    pub fn consume(&mut self, key: Key, through: u32) -> u32 {
        let Some(i) = self.find(key) else {
            return 0;
        };
        #[cfg(verus_only)]
        proof! { summand(self.live@, i as int, true); }
        let s = &mut self.live[i];
        let n = rules::release_count(s.received, s.receive.held, through);
        rules::release(&mut s.receive, n);
        // Reading restarts the clock of a whole upload.
        if n != 0 && s.ends.remote {
            s.upload.last = self.now;
        }
        rules::release(&mut self.receive, n);
        #[cfg(verus_only)]
        proof! { changed(*old(self), *self, i as int); }
        n
    }

    /// Batch up to half a window, but signal a stall even before the first release.
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*self),
        ensures due(*self, key, r),
        no_unwind
    ))]
    pub fn grant_due(&self, key: Option<Key>) -> bool {
        let (credit, window) = match key {
            None => (&self.receive, MIB),
            Some(k) => {
                let Some(i) = self.find(k) else { return false };
                (&self.live[i].receive, INITIAL)
            }
        };
        rules::grant_due(credit, window)
    }

    /// Select a grant only when due or forced by a discard or a draining peer.
    /// Reserve output first, as for [`Self::grant`].
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        ensures coalesced(*old(self), *final(self), key, force, r),
        no_unwind
    ))]
    pub fn grant_coalesced(&mut self, key: Option<Key>, force: bool) -> u32 {
        if force || self.grant_due(key) {
            self.grant(key)
        } else {
            0
        }
    }

    /// Irrevocably select a coalesced WINDOW_UPDATE (None for connection).
    /// Zero means no frame. Reserve output first; never replay a selection.
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        ensures granted(*old(self), *final(self), key, r),
        no_unwind
    ))]
    pub fn grant(&mut self, key: Option<Key>) -> u32 {
        let Some(k) = key else {
            return rules::grant(&mut self.receive);
        };
        let Some(i) = self.find(k) else {
            return 0;
        };
        if self.live[i].ends.remote {
            0
        } else {
            let n = rules::grant(&mut self.live[i].receive);
            #[cfg(verus_only)]
            proof! { changed(*old(self), *self, i as int); }
            n
        }
    }

    /// Reserve response bytes before enqueue. False leaves ownership with the caller.
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        ensures queued(*old(self), *final(self), key, n, r),
    ))]
    pub fn queue(&mut self, key: Key, n: u32) -> bool {
        let Some(i) = self.find(key) else {
            return false;
        };
        let s = &self.live[i];
        if s.ends.local || n > 65_536 - s.queued || n > MIB - self.queued {
            return false;
        }
        // More bytes at the instant of the last commit continue the same demand.
        // Otherwise a producer of small pieces hides a peer that takes them slowly.
        let s = &mut self.live[i];
        if s.queued == 0 && s.download.last != self.now {
            s.download = Progress::begin(self.now);
        }
        if self.queued == 0 && self.download.last != self.now {
            self.download = Progress::begin(self.now);
        }
        s.queued += n;
        self.queued += n;
        #[cfg(verus_only)]
        proof! {
            changed(*old(self), *self, i as int);
            assert(timed(self.download, self.now));
            assert(valid(*self));
            assert(rows(*old(self), *self, 0, 0, 0, 0));
            assert(kept(*old(self), *self, key.id));
            assert(!stale_key(*old(self), key));
            assert(self.live@[i as int].queued == old(self).live@[i as int].queued + n);
            assert(self.live@[i as int].id == key.id && !self.live@[i as int].ends.local);
        }
        true
    }

    /// Largest unpadded DATA selection now, capped at the minimum peer frame limit.
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*self),
        ensures r <= 16384, stale_key(*self,key) ==> r == 0, writable_count(*self,key,r as int),
    ))]
    pub fn writable(&self, key: Key) -> u32 {
        let Some(i) = self.find(key) else {
            return 0;
        };
        let s = &self.live[i];
        s.queued
            .min(16_384)
            .min(self.send.min(s.send).max(0) as u32)
    }

    /// Commit n queued unpadded bytes or a zero-byte END_STREAM (including
    /// HEADERS). Reserve output first. A failed selection leaves both windows intact.
    #[cfg_attr(verus_only, verus_spec(r => requires valid(*old(self)),
        ensures committed(*old(self), *final(self), key, n, r),
            accepted(*old(self), key, n, end, r),
            r ==> progress(*old(self), *final(self), key, n, end),
    ))]
    pub fn commit(&mut self, key: Key, n: u32, end: bool) -> bool {
        let Some(i) = self.find(key) else {
            return false;
        };
        #[cfg(verus_only)]
        proof! { summand(self.live@, i as int, false); }
        let s = &self.live[i];
        if s.ends.local
            || n > 16_384
            || n > s.queued
            || (end && n != s.queued)
            || (!end && n == 0)
            || !rules::debit(&mut self.send, &mut self.live[i].send, n)
        {
            #[cfg(verus_only)]
            proof! { assert(self.live@ =~= old(self).live@); }
            return false;
        }
        let s = &mut self.live[i];
        self.probe |= n != 0;
        s.queued -= n;
        self.queued -= n;
        s.download.record(self.now, n);
        self.download.record(self.now, n);
        #[cfg(verus_only)]
        proof! { changed(*old(self), *self, i as int); }
        if end {
            self.close(i, true, false);
        }
        true
    }
}
