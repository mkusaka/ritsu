use super::{slot::Slot, *};
use crate::Response;
use ritsu::sync::Notify;
use ritsu_http_proto::{
    encode_last_chunk, encode_response,
    h2::{
        hpack::{encode, Block, Field},
        streams::Request,
    },
    write_date, BodyLength, Headers, Method, Status,
};
use std::borrow::Cow;
use std::sync::{
    atomic::{
        AtomicBool, AtomicUsize,
        Ordering::{Acquire, Relaxed, Release},
    },
    Arc, Mutex,
};

use ledger::Counter;
pub(super) use ledger::MIB;
// Wire buffers, stream tables, control queue and one bounded HPACK decode.
pub(super) const BASE: usize = 448 * 1024;
pub(super) const HEAD: usize = 256 * 1024;
/// The fixed storage of one stream, beside its request head.
const STREAM: usize = 32 * 1024;
/// Most bytes that the open request heads of one connection keep beyond [STREAM] each.
pub(super) const HEADS: usize = MIB;

/// What a request head keeps beyond [STREAM].
pub(super) fn head_bytes(r: &Request) -> usize {
    // The packed decoder already compacts. Include the 12-byte prefix and allow every
    // name to have a separately owned sensitivity mark.
    let mut bytes =
        r.target().len() + r.scheme().len() + r.authority().len() + r.method.as_str().len();
    for (name, value) in r.headers().iter() {
        bytes += 12 + name.len() * 2 + value.len() + size_of::<String>();
    }
    bytes
}
pub(crate) const CHUNK: usize = 8192;
pub(crate) struct Server(pub AtomicUsize, pub usize);
#[cfg(test)]
impl Default for Server {
    fn default() -> Self {
        Self(AtomicUsize::new(0), 512 * MIB)
    }
}
#[path = "charges.rs"]
mod charges;
pub(crate) use charges::Charge;
use charges::Tally;
pub(crate) struct Budget {
    server: Arc<Server>,
    pub used: AtomicUsize,
    pub output: AtomicUsize,
    pub ready: Notify,
    signalled: AtomicBool,
    starved: AtomicBool,
    #[cfg(test)]
    pub locks: AtomicUsize,
    #[cfg(test)]
    pub cancel_checks: AtomicUsize,
    #[cfg(test)]
    pub signals: AtomicUsize,
}
impl Budget {
    pub fn new(server: Arc<Server>) -> Option<Arc<Self>> {
        Self::admit(server, BASE)
    }
    pub fn http1(server: Arc<Server>, limits: ritsu_http_proto::Limits) -> Option<Arc<Self>> {
        // Both field arenas can double, including a 12-byte prefix per entry.
        let fields = limits.headers.checked_add(1)?.checked_mul(24)?;
        let buffers = limits
            .head_bytes
            .checked_add(limits.trailer_bytes)?
            .checked_add(limits.chunk_line)?
            .checked_add(fields)?;
        let bytes = buffers
            .checked_mul(2)?
            .checked_add(limits.start_line)?
            .checked_add(64 * 1024)?;
        Self::admit(server, bytes)
    }
    fn admit(server: Arc<Server>, bytes: usize) -> Option<Arc<Self>> {
        if bytes > 16 * MIB || !Tally(&server.0).claim(bytes, server.1) {
            return None;
        }
        Some(Arc::new(Self {
            server,
            used: AtomicUsize::new(bytes),
            output: AtomicUsize::new(0),
            ready: Notify::new(),
            signalled: AtomicBool::new(false),
            starved: AtomicBool::new(false),
            #[cfg(test)]
            locks: AtomicUsize::new(0),
            #[cfg(test)]
            cancel_checks: AtomicUsize::new(0),
            #[cfg(test)]
            signals: AtomicUsize::new(0),
        }))
    }
    pub fn begin_collect(&self) {
        // A producer either published before this swap or owes a new signal.
        self.signalled.swap(false, Acquire);
    }
    /// Whether to wake the streams that found the output full. True only with space
    /// for any piece, so that each round of retries admits one and nobody spins.
    pub fn relieved(&self) -> bool {
        self.starved.load(Relaxed)
            && self.output.load(Relaxed) + PAGE <= MIB
            && self.starved.swap(false, Relaxed)
    }
}
impl Drop for Budget {
    fn drop(&mut self) {
        settlement::release_base(&mut Tally(&self.server.0), *self.used.get_mut());
    }
}

pub(crate) enum Piece<'a> {
    Copy(&'a [u8]),
    Keep(Cow<'static, [u8]>),
}
impl AsRef<[u8]> for Piece<'_> {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Copy(b) => b,
            Self::Keep(b) => b,
        }
    }
}

pub(super) struct Command {
    pub headers: bool,
    pub end: bool,
    pub bytes: Cow<'static, [u8]>,
    _charge: Option<Charge>,
}
impl Command {
    /// A built-in reply. It retains nothing, so a full budget cannot refuse it.
    pub fn fixed(bytes: &'static [u8]) -> Self {
        Self {
            headers: true,
            end: true,
            bytes: Cow::Borrowed(bytes),
            _charge: None,
        }
    }
    #[cfg(test)]
    pub fn new(b: &Arc<Budget>, headers: bool, end: bool, data: &[u8]) -> Result<Self, ()> {
        Self::piece(b, headers, end, &mut Piece::Copy(data))?.ok_or(())
    }
    /// None leaves the data in place while the output is full.
    fn piece(
        b: &Arc<Budget>,
        headers: bool,
        end: bool,
        data: &mut Piece<'_>,
    ) -> Result<Option<Self>, ()> {
        let len = (*data).as_ref().len();
        // An empty END_STREAM still needs a receipt but retains no payload.
        let charge = if len == 0 {
            None
        } else {
            let Some(charge) = b.queue(len)? else {
                return Ok(None);
            };
            Some(charge)
        };
        Ok(Some(Self {
            headers,
            end,
            bytes: match std::mem::replace(data, Piece::Copy(&[])) {
                Piece::Copy(b) => Cow::Owned(b.to_vec()),
                Piece::Keep(b) => b,
            },
            _charge: charge,
        }))
    }
}
pub(super) struct State {
    pages: VecDeque<(Vec<u8>, Charge)>,
    offset: usize,
    pub through: u32,
    pub eof: bool,
    // The reply ended before the body was read. The rest is gone, which is not its end.
    lost: bool,
    pub trailers: Option<Headers>,
    // Keep tiny writes bounded too. Only the terminal command needs a receipt.
    queue: [Option<Command>; 2],
    waiting: bool,
    active: usize,
    pub slot: Slot<Command>,
    pub started: bool,
    pub returned: bool,
}
impl State {
    pub fn take_command(&mut self, held: usize) -> (Option<Command>, bool) {
        let next = locked::activate(&mut self.queue, &mut self.slot, &mut self.active, held);
        (next, held == 0 && std::mem::take(&mut self.waiting))
    }
    pub fn written(&mut self, len: usize, terminal: bool) -> (Option<Command>, bool) {
        self.active -= len;
        if self.active == 0 && !terminal {
            self.take_command(0)
        } else {
            (None, std::mem::take(&mut self.waiting))
        }
    }
    pub fn discard(&mut self) {
        self.lost = request_pages::discard(&mut self.pages, self.eof);
    }
    pub fn needs_page(&self) -> bool {
        self.pages.back().is_none_or(|(p, _)| p.len() == PAGE)
    }
    pub fn install(
        &mut self,
        budget: &Arc<Budget>,
        buf: &mut Vec<u8>,
        len: usize,
        end: bool,
    ) -> Result<(), ()> {
        let Some(charge) = budget.reserve(PAGE, false) else {
            self.pages.clear();
            self.offset = 0;
            return Err(());
        };
        ledger::install(&mut self.pages, buf, vec![0; PAGE], len, charge);
        self.eof = end;
        Ok(())
    }
    pub fn push(&mut self, budget: &Arc<Budget>, bytes: &[u8], end: bool) -> Result<(), ()> {
        let stored = request_pages::push(&mut self.pages, self.offset, bytes, || {
            budget.reserve(PAGE, false)
        });
        if stored.is_err() {
            // The pages are gone, and a reader can still come before the stream ends.
            self.offset = 0;
        }
        stored?;
        self.eof = end;
        Ok(())
    }
    fn read(&mut self, dst: &mut [u8]) -> Result<Option<usize>, ()> {
        request_pages::readable(self.lost, &self.slot)?;
        Ok(request_pages::read(
            &mut self.pages,
            &mut self.offset,
            &mut self.through,
            self.eof,
            dst,
        ))
    }
}
pub(crate) struct Mail {
    state: Mutex<State>,
    dirty: AtomicBool,
    pub changed: Notify,
    pub budget: Arc<Budget>,
    _charge: Charge,
    // The open heads of the connection, and this stream's part of them.
    heads: Arc<AtomicUsize>,
    head: usize,
}
impl Drop for Mail {
    fn drop(&mut self) {
        Tally(&self.heads).release(self.head);
    }
}
impl Mail {
    /// None when the request head does not fit beside the heads already open.
    pub fn new(
        mut charge: Charge,
        heads: &Arc<AtomicUsize>,
        request: Option<&Request>,
        end: bool,
    ) -> Option<Arc<Self>> {
        // Reserve trailers up front. A built-in 501 never creates an Endpoint to drop.
        let returned = request.is_none();
        let head = request.map_or(0, head_bytes);
        if !Tally(heads).claim(head, HEADS) {
            return None;
        }
        charge.shrink(STREAM + head);
        Some(Arc::new(Self {
            budget: charge.budget.clone(),
            _charge: charge,
            heads: heads.clone(),
            head,
            changed: Notify::new(),
            dirty: AtomicBool::new(false),
            state: Mutex::new(State {
                pages: VecDeque::new(),
                offset: 0,
                through: 0,
                eof: end,
                lost: false,
                trailers: None,
                queue: [None, None],
                waiting: false,
                active: 0,
                slot: Slot::Empty,
                started: returned,
                returned,
            }),
        }))
    }
    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        #[cfg(test)]
        self.budget.locks.fetch_add(1, Relaxed);
        self.state.lock().unwrap()
    }
    pub fn revisit(&self) {
        self.dirty.store(true, Release);
    }
    pub fn take_dirty(&self) -> bool {
        self.dirty.load(Acquire) && self.dirty.swap(false, Acquire)
    }
    pub fn signal(&self) {
        self.revisit();
        if self.budget.signalled.swap(true, Release) {
            return;
        }
        #[cfg(test)]
        self.budget.signals.fetch_add(1, Relaxed);
        self.budget.ready.notify_one();
    }
    pub fn close(&self) {
        let old = {
            let mut s = self.lock();
            s.pages.clear();
            s.trailers = None;
            let State { queue, slot, .. } = &mut *s;
            locked::close(queue, slot)
        };
        drop(old);
        self.changed.notify_one();
    }
}

pub(crate) struct Endpoint {
    #[allow(dead_code, reason = "Read by the facade, not driver-only replays.")]
    pub stream_id: u32,
    pub request: Request,
    pub mail: Arc<Mail>,
    pub started: bool,
    // Only the endpoint uses this hint. Shared sends can consume the same signal.
    pub(super) wait_for_page: AtomicBool,
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        let mut state = self.mail.lock();
        state.returned = true;
        let abandoned = self.started && matches!(state.slot, Slot::Empty);
        drop(state);
        if abandoned {
            self.mail.close();
        }
        self.mail.signal();
    }
}
struct Pending<'a>(&'a Mail);
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.0.close();
        self.0.signal();
    }
}
impl Endpoint {
    pub async fn read(&mut self, dst: &mut [u8]) -> Result<usize, ()> {
        *self.wait_for_page.get_mut() = false;
        loop {
            let n = self.mail.lock().read(dst)?;
            if let Some(n) = n {
                if n != 0 {
                    self.mail.signal();
                }
                return Ok(n);
            }
            self.mail.changed.notified().await;
        }
    }
    pub async fn read_chunk(&mut self) -> Result<Vec<u8>, ()> {
        // DATA, trailers and close all leave a signal. Clear before a cancellable wait.
        if std::mem::take(self.wait_for_page.get_mut()) {
            self.mail.changed.notified().await;
        }
        loop {
            {
                let mut s = self.mail.lock();
                request_pages::readable(s.lost, &s.slot)?;
                let State {
                    pages,
                    offset,
                    through,
                    eof,
                    ..
                } = &mut *s;
                if let Some((page, charge, offset, wait)) =
                    ledger::take(pages, offset, through, *eof)
                {
                    *self.wait_for_page.get_mut() = wait;
                    let (mut page, offset) = settlement::release_page((page, charge, offset));
                    drop(s);
                    self.mail.signal();
                    page.drain(..offset);
                    return Ok(page);
                }
                if s.eof {
                    return Ok(Vec::new());
                }
            }
            self.mail.changed.notified().await;
        }
    }
    pub fn trailers(&self) -> Option<Headers> {
        let state = self.mail.lock();
        if state.lost || !state.pages.is_empty() {
            return None;
        }
        state.trailers.clone()
    }
    pub(crate) async fn send(&self, headers: bool, end: bool, data: &[u8]) -> Result<(), ()> {
        self.send_piece(headers, end, Piece::Copy(data)).await
    }
    pub(crate) async fn body(&self, data: Piece<'_>, end: bool) -> Result<(), ()> {
        let len = data.as_ref().len();
        if let Piece::Keep(Cow::Borrowed(bytes)) = data {
            for (i, chunk) in bytes.chunks(PAGE).enumerate() {
                self.send_piece(
                    false,
                    end && (i + 1) * PAGE >= len,
                    Piece::Keep(Cow::Borrowed(chunk)),
                )
                .await?;
            }
        } else if len > PAGE {
            // A single pending suffix must not pin an unbounded application allocation.
            for (i, chunk) in data.as_ref().chunks(PAGE).enumerate() {
                self.send(false, end && (i + 1) * PAGE >= len, chunk)
                    .await?;
            }
        } else if len != 0 {
            let piece = match data {
                Piece::Keep(Cow::Owned(v)) if v.capacity() != len => {
                    Piece::Keep(Cow::Owned(v.into_boxed_slice().into_vec()))
                }
                other => other,
            };
            self.send_piece(false, end, piece).await?;
        }
        Ok(())
    }
    async fn send_piece(&self, headers: bool, end: bool, mut data: Piece<'_>) -> Result<(), ()> {
        self.wait_for_page.store(false, Relaxed);
        // Failure after a previous chunk is just as terminal as cancellation.
        let mut pending = Pending(&self.mail);
        let receipt = loop {
            let starved = {
                let mut state = pending.0.lock();
                if !matches!(state.slot, Slot::Empty) {
                    return Err(());
                }
                // Include the driver's active piece and the terminal slot in the old 32 KiB cap.
                let fits = locked::room(&state.queue, state.active, data.as_ref().len(), end);
                if fits {
                    let command = Command::piece(&self.mail.budget, headers, end, &mut data)?;
                    if let Some(command) = command {
                        state.started |= self.started;
                        let State { queue, slot, .. } = &mut *state;
                        break locked::enqueue(pending.0, queue, slot, command, end)
                            .map_err(|_| ())?;
                    }
                }
                state.waiting = true;
                fits
            };
            if starved {
                // Space may have returned before the mark. The driver looks again.
                self.mail.signal();
            }
            self.mail.changed.notified().await;
        };
        self.mail.signal();
        if let Some(mail) = receipt {
            // Enqueue left Ready. The sole waiter gets even an early flush or
            // close signal; a stale signal still requires a receipt check.
            pending.0 = mail;
            loop {
                pending.0.changed.notified().await;
                let next = locked::finish(pending.0, &pending.0.lock().slot)?;
                let Some(mail) = next else { break };
                pending.0 = mail;
            }
        }
        std::mem::forget(pending);
        Ok(())
    }
    pub async fn respond(&mut self, r: Response, trailers: Headers) -> Result<(), ()> {
        if self.started
            || r.status.is_informational()
            || ((r.status.is_bodiless() || r.status == Status::RESET_CONTENT) && !r.body.is_empty())
        {
            return Err(());
        }
        let head = self.request.method == Method::Head;
        if (head || r.status.is_bodiless()) && !trailers.is_empty() {
            return Err(());
        }
        // Both encoded blocks can survive an await. Count capacity, not payload length.
        let mut encoded = self.mail.budget.reserve(4 * CHUNK, false).ok_or(())?;
        let first = block(Some((r.status, Some(r.body.len() as u64))), &r.headers)?;
        let last = block(None, &trailers)?;
        encoded.shrink(first.capacity() + last.capacity());
        let body = if head { Vec::new() } else { r.body };
        self.started = true;
        self.send(true, body.is_empty() && last.is_empty(), &first)
            .await?;
        self.body(Piece::Keep(Cow::Owned(body)), last.is_empty())
            .await?;
        if !last.is_empty() {
            self.send(true, true, &last).await?;
        }
        Ok(())
    }
}

pub(crate) fn block(
    status: Option<(Status, Option<u64>)>,
    headers: &Headers,
) -> Result<Vec<u8>, ()> {
    let mut fields = vec![];
    let mut left = CHUNK;
    for (name, value) in headers.iter() {
        left = left.checked_sub(name.len() + value.len() + 32).ok_or(())?;
    }
    // Reuse exactly the H1 managed and forbidden-name checks, including future changes.
    let mut scratch = vec![];
    if let Some((status, len)) = status {
        if !headers.is_empty() {
            encode_response(&mut scratch, status, headers, BodyLength::None, None)
                .map_err(|_| ())?;
        }
        fields.push(Field {
            name: b":status".to_vec(),
            value: status.code().to_string().into_bytes(),
            sensitive: false,
        });
        if let Some(len) = len.filter(|_| !status.is_bodiless()) {
            fields.push(Field {
                name: b"content-length".to_vec(),
                value: len.to_string().into_bytes(),
                sensitive: false,
            });
        }
        if !headers.contains("date") {
            let mut value = Vec::with_capacity(29);
            write_date(&mut value);
            fields.push(Field {
                name: b"date".to_vec(),
                value,
                sensitive: false,
            });
        }
    } else if headers.is_empty() {
        return Ok(Vec::new());
    } else {
        encode_last_chunk(&mut scratch, headers).map_err(|_| ())?;
    }
    for (name, value) in headers.iter() {
        fields.push(Field {
            name: name.to_ascii_lowercase().into_bytes(),
            value: value.into(),
            sensitive: true,
        });
    }
    let bytes = encode(
        if status.is_some() {
            Block::Head
        } else {
            Block::Trailers
        },
        &fields,
    )
    .map_err(|_| ())?;
    if bytes.len() > CHUNK {
        return Err(());
    }
    Ok(bytes)
}
