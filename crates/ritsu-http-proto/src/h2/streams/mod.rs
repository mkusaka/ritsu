//! Server stream state, driven by validated codec events and monotone milliseconds.
//! A returned error ends the connection. A Reset action ends just its stream.
//! Reserve space for the action before calling; never replay a consumed event.
#[cfg(test)]
mod field_tests;
mod fields;
mod input;
mod limits;
mod rules;
#[cfg(test)]
mod tests;

use super::frame::{Frame, Payload};
use super::hpack;
pub use fields::{Fields, Request};
use limits::{Cost, Progress, Rates};
use rules::{Credit, Ends};

const INITIAL: u32 = 65_535;
const MIB: u32 = 1 << 20;
const MAX: usize = 100;
const LAST: u32 = 0x7fff_ffff;

/// A command destination. Connection epochs must not be reused while commands exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    connection: u64,
    id: u32,
}

impl Key {
    /// Wire identifier for output.
    pub fn id(self) -> u32 {
        self.id
    }
}

/// Wire error codes used by the stream layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Error {
    /// Early response flushed; stop the unread request.
    NoError = 0,
    /// Invalid sequencing, field or identifier.
    Protocol = 1,
    /// Window exceeded or overflowed.
    FlowControl = 3,
    /// The peer did not confirm our SETTINGS.
    SettingsTimeout = 4,
    /// Input after remote END_STREAM.
    StreamClosed = 5,
    /// Bad PRIORITY length.
    FrameSize = 6,
    /// No application effects; may retry.
    Refused = 7,
    /// Aborted or timed out.
    Cancel = 8,
    /// Invalid HPACK block.
    Compression = 9,
    /// Resource policy exceeded.
    EnhanceYourCalm = 11,
}

/// Exactly one action per input. ACK and reset actions reserve a control slot;
/// retire it with [`Streams::control_sent`] when selected for output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

#[derive(Default)]
struct Block {
    id: u32,
    start: u64,
    end: bool,
    count: u8,
    trailers: bool,
    bytes: Vec<u8>,
}

/// One bounded stream table per connection. Dropping it cancels all protocol
/// state; the owner still has to stop children and release their storage.
pub struct Streams {
    connection: u64,
    high: u32,
    dispatched: u32,
    cut: Option<u32>,
    peer_cut: u32,
    live: Vec<Stream>,
    idle: Vec<u32>,
    receive: Credit,
    send: i64,
    initial: u32,
    block: Block,
    decoder: hpack::Decoder,
    rates: Rates,
    now: u64,
    awaiting: Option<u64>,
    controls: u8,
    probe: bool,
    queued: u32,
    download: Progress,
    transport: Option<Progress>,
}

impl Streams {
    /// Start at time zero. Reserve 1 MiB of receive space before selecting
    /// the first connection grant; only 65,535 bytes are spendable initially.
    pub fn new(connection: u64) -> Self {
        Self {
            connection,
            high: 0,
            dispatched: 0,
            cut: None,
            peer_cut: LAST,
            live: Vec::new(),
            idle: Vec::new(),
            receive: Credit {
                free: INITIAL,
                held: 0,
                pending: MIB - INITIAL,
            },
            send: INITIAL.into(),
            initial: INITIAL,
            block: Block::default(),
            decoder: hpack::Decoder::default(),
            rates: Rates::new(),
            now: 0,
            awaiting: None,
            controls: 0,
            probe: false,
            queued: 0,
            download: Progress::default(),
            transport: None,
        }
    }

    fn key(&self, id: u32) -> Key {
        Key {
            connection: self.connection,
            id,
        }
    }

    fn find(&self, key: Key) -> Option<usize> {
        self.live
            .iter()
            .position(|s| rules::matches(self.connection, s.id, key.connection, key.id))
    }

    /// Stop admission. Repeated GOAWAYs cannot increase the retry boundary.
    pub fn stop(&mut self) -> u32 {
        let last = rules::lower(self.cut.unwrap_or(LAST), self.dispatched);
        self.cut = Some(last);
        last
    }

    fn control(&mut self) -> Result<(), Error> {
        if self.controls == 128 {
            return Err(Error::EnhanceYourCalm);
        }
        self.controls += 1;
        Ok(())
    }

    /// Retire exactly one committed control action, not each short write.
    pub fn control_sent(&mut self) {
        self.controls = self
            .controls
            .checked_sub(1)
            .expect("no outstanding control action");
    }

    /// Start the receipt deadline when the codec finishes a local SETTINGS write.
    pub fn settings_written(&mut self) {
        self.awaiting.get_or_insert(self.now);
    }

    /// Record accepted transport bytes and whether any output still needs writing.
    pub fn written(&mut self, bytes: u32, pending: bool) {
        if pending {
            self.transport
                .get_or_insert_with(|| Progress::begin(self.now))
                .record(self.now, bytes);
        } else {
            self.transport = None;
        }
    }

    /// Advance before input or output and on timer expiry. Repeat at the same
    /// instant until None to drain simultaneous stream cancellations.
    pub fn tick(&mut self, now: u64) -> Result<Action<'static>, Error> {
        assert!(now >= self.now);
        self.now = now;
        if self.awaiting.is_some_and(|at| now - at >= 10_000) {
            return Err(Error::SettingsTimeout);
        }
        if (self.block.id != 0 && now - self.block.start >= 10_000)
            || self.transport.as_ref().is_some_and(|p| p.slow(now))
            || (self.queued != 0 && self.send == 0 && self.download.slow(now))
        {
            return Err(Error::EnhanceYourCalm);
        }
        for s in &self.live {
            if now - s.opened >= 300_000
                || (!s.ends.remote && s.upload.slow(now))
                || (s.queued != 0 && s.download.slow(now))
            {
                return self.reject(s.id, Error::Cancel);
            }
        }
        Ok(Action::None)
    }

    fn remove(&mut self, i: usize) {
        let s = self.live.swap_remove(i);
        self.queued -= s.queued;
        // The endpoint is terminal; all unread bytes are discarded, never
        // credited to the stream. Stale consumption reports miss the lookup.
        rules::release(&mut self.receive, s.receive.held);
    }

    fn close(&mut self, i: usize, local: bool, remote: bool) {
        let ends = rules::finish(self.live[i].ends, local, remote);
        if ends.local && ends.remote {
            self.remove(i);
        } else {
            self.live[i].ends = ends;
        }
    }

    fn reject(&mut self, id: u32, error: Error) -> Result<Action<'static>, Error> {
        if error != Error::NoError {
            self.rates.pay(Cost::Local, self.now)?;
        }
        self.control()?;
        if let Some(i) = self.find(self.key(id)) {
            self.close(i, true, true);
        }
        Ok(Action::Reset(id, error))
    }

    /// Report a DATA delivery that could not acquire storage, before the next frame.
    pub fn discard_data(&mut self, key: Key) -> Result<Action<'static>, Error> {
        self.rates.pay(Cost::Tiny, self.now)?;
        self.cancel(key)
    }

    /// Abort a live stream, or cancel unread input after flushing an early reply.
    /// A stale command is inert.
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
    pub fn consume(&mut self, key: Key, through: u32) -> u32 {
        let Some(i) = self.find(key) else {
            return 0;
        };
        let s = &mut self.live[i];
        let n = rules::release_count(s.received, s.receive.held, through);
        rules::release(&mut s.receive, n);
        rules::release(&mut self.receive, n);
        n
    }

    /// Batch releases up to half the receive window. At zero credit even
    /// a smaller release can unblock the peer. Does not select or debit.
    #[cfg(feature = "unstable-h2")]
    pub fn grant_due(&self, key: Option<Key>) -> bool {
        let (credit, window) = match key {
            None => (&self.receive, MIB),
            Some(k) => {
                let Some(i) = self.find(k) else { return false };
                (&self.live[i].receive, INITIAL)
            }
        };
        credit.free == 0 || credit.pending >= window.div_ceil(2)
    }

    /// Irrevocably select a coalesced WINDOW_UPDATE (None for connection).
    /// Zero means no frame. Reserve output first; never replay a selection.
    pub fn grant(&mut self, key: Option<Key>) -> u32 {
        let Some(k) = key else {
            return rules::grant(&mut self.receive);
        };
        let Some(i) = self.find(k) else {
            return 0;
        };
        let s = &mut self.live[i];
        if s.ends.remote {
            0
        } else {
            rules::grant(&mut s.receive)
        }
    }

    /// Reserve response bytes before enqueue. False leaves ownership with the caller.
    pub fn queue(&mut self, key: Key, n: u32) -> bool {
        let Some(i) = self.find(key) else {
            return false;
        };
        let s = &mut self.live[i];
        if s.ends.local || n > 65_536 - s.queued || n > MIB - self.queued {
            return false;
        }
        if s.queued == 0 {
            s.download = Progress::begin(self.now);
        }
        if self.queued == 0 {
            self.download = Progress::begin(self.now);
        }
        s.queued += n;
        self.queued += n;
        true
    }

    /// Largest unpadded DATA selection now, capped at the minimum peer frame limit.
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
    pub fn commit(&mut self, key: Key, n: u32, end: bool) -> bool {
        let Some(i) = self.find(key) else {
            return false;
        };
        let s = &mut self.live[i];
        if s.ends.local
            || n > 16_384
            || n > s.queued
            || (end && n != s.queued)
            || (!end && n == 0)
            || !rules::debit(&mut self.send, &mut s.send, n)
        {
            return false;
        }
        self.probe |= n != 0;
        s.queued -= n;
        self.queued -= n;
        s.download.record(self.now, n);
        self.download.record(self.now, n);
        if end {
            self.close(i, true, false);
        }
        true
    }
}
